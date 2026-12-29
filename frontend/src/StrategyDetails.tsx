import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  ApiError, strategyApi,
  type DecisionRow, type DetailFilter, type DetailKind, type DetailSort, type DetailPage, type FillRow, type InstrumentView, type PositionView, type ResultRef, type RoleValue,
} from "./api";
import { readAllRows, saveCsv, toCsv, type CsvKind } from "./detailsCsv";
import { keyOf, t, useLang, type MessageKey } from "./i18n";
import { tn } from "./i18n/nodes";

/** The tables the Service sorts (strategy.md §6, 並べ替え). */
/** How an order is said: a date column old to new, the others small to large. */
const orderWords = (key: string): [MessageKey, MessageKey] => /_time$|^as_of$/.test(key) ? [keyOf("det.ord.dateAsc"), keyOf("det.ord.dateDesc")] : [keyOf("det.ord.numAsc"), keyOf("det.ord.numDesc")];
const SORTABLE = new Set<DetailKind>(["trades", "orders", "instruments", "holdings"]);
import { shadeClass } from "./InstrumentTrace";
import { TimeChart, type ChartMark, type TradeBand } from "./StrategyChart";
import {
  dayOf, instrumentCode, instrumentIdOf, number, orderReasonLabel, orderStatusLabel, outcomeLabel, percent, qualificationLabel, reasonLabel, strategyGuidance, yen, yenText,
} from "./strategyLabels";

const KINDS: { kind: DetailKind; label: MessageKey }[] = [
  { kind: "decisions", label: keyOf("det.kind.decisions") },
  { kind: "trades", label: keyOf("det.kind.trades") },
  { kind: "orders", label: keyOf("det.kind.orders") },
  { kind: "contributions", label: keyOf("det.kind.contributions") },
  { kind: "instruments", label: keyOf("det.kind.instruments") },
  { kind: "holdings", label: keyOf("det.kind.holdings") },
  { kind: "volume_limits", label: keyOf("det.kind.volumeLimits") },
];

function messageOf(error: unknown): string {
  if (error instanceof ApiError) return strategyGuidance(error.code) ?? error.message;
  return error instanceof Error ? error.message : String(error);
}

/** An Exit that reads the held position, or an exit1, is not computed on some rows (no value, no reason). */
const condition = (v: RoleValue | null) => v === null ? t("det.cond.unspecified") : v.value === null ? (v.reason === null ? "—" : t("det.cond.unknown", { reason: reasonLabel(v.reason) })) : v.value === 1 ? t("det.cond.met") : t("det.cond.notMet");

const shortText = (text: string, max = 40) => text.length > max ? `${text.slice(0, max - 1)}…` : text;

/** An Exit term on one line: the variable's `@comment` first (its name small beside it), else the name, else the expression shortened (in full on hover). */
function termName(t: PositionView["exit_terms"][number]): ReactNode {
  if (t.comment && t.name) return <><span title={t.text}>{t.comment}</span><small className="muted strategy-structure-name"> {t.name}</small></>;
  if (t.name) return <code title={t.text}>{t.name}</code>;
  return <code title={t.text}>{shortText(t.text)}</code>;
}

/** What the decision read of the held position: days held, entry price, high since entry, lots, stage and the Exit's `|` terms. */
function held(r: DecisionRow): ReactNode {
  if (!r.held) return "—";
  const p = r.position;
  if (!p) return t("det.held.yes");
  return <>{t("det.held.yes")}<small className="strategy-position">
    {t(p.stage > 0 ? keyOf("det.held.detailPartial") : keyOf("det.held.detail"), { n: p.bars_held, entry: yen(p.entry_price), high: p.high_since_entry === null ? "—" : yen(p.high_since_entry), lots: p.lots })}
    {p.exit_terms.map(t => <span key={t.text}><br />{termName(t)}: {condition(t)}</span>)}
  </small></>;
}
const score = (v: RoleValue) => v.value === null ? t("det.cond.unknown", { reason: reasonLabel(v.reason ?? "") }) : number(v.value);

/** The instrument's id (a button when it opens the instrument view) and its name below. */
function Instrument({ id, names, onSelect }: { id: string; names: Map<string, string>; onSelect?: (id: string) => void }) {
  const name = names.get(id);
  return <>{onSelect ? <button type="button" className="link" title={id} onClick={() => onSelect(id)}>{instrumentCode(id)}</button> : <span title={id}>{instrumentCode(id)}</span>}
    {name && <small className="strategy-name">{name}</small>}</>;
}

/** A share count with its unit. */
const shares = (n: number) => t("det.sharesN", { n: yen(n) });

/** The decisions that sell a part of the holding (exit1〜exit4): their sell does not close the holding. */
const PARTIAL_SELLS = new Set(["EXIT_STAGE1", "EXIT_STAGE2", "EXIT_STAGE3", "EXIT_STAGE4"]);
/** The days whose decision sold a part (any stage), for `holdingBands` and `tradeBandsOf`. */
export const partialSellDays = (decisions: { outcome: string; observation_day: string }[]) =>
  decisions.filter(d => PARTIAL_SELLS.has(d.outcome)).map(d => d.observation_day);

/** Decision outcomes offered by the table's filter, in the table's order of interest. */
const OUTCOME_FILTER = [
  "CANDIDATE", "ENTRY_BELOW_THRESHOLD", "INSUFFICIENT_CURRENT_CASH", "EXIT_CONDITION_MATCHED", "EXIT_SELL", "DELISTING_SELL", "EXIT_STAGE1", "EXIT_STAGE2", "EXIT_STAGE3", "EXIT_STAGE4", "POSITION_LIMIT_REACHED", "ALLOCATION_SHARE_INSUFFICIENT", "HUMAN_PASSED", "HUMAN_UNASKED",
  "ENTRY_INPUT_UNAVAILABLE", "FILTER_NOT_MATCHED", "FILTER_INPUT_UNAVAILABLE", "SELECTION_NOT_MATCHED", "SELECTION_INPUT_UNAVAILABLE", "BUYS_HALTED", "EXIT_INPUT_UNAVAILABLE", "PRICE_ROW_MISSING", "NOT_QUALIFIED",
];

function DecisionTable({ rows, names, onSelect }: { rows: DecisionRow[]; names: Map<string, string>; onSelect?: (id: string) => void }) {
  useLang();
  const exit1 = rows.some(r => r.exit1 !== undefined);
  const selection = rows.some(r => r.selection !== undefined);
  return <div className="asset-scroll"><table className="strategy-table">
    <thead><tr><th>{t("det.col.observationDay")}</th><th>{t("det.col.instrument")}</th><th>{t("det.col.qualS")}</th><th>{t("det.col.qualD")}</th><th>Condition</th><th>{t("det.col.score")}</th>{selection && <th>{t("det.col.selection")}</th>}<th>Exit</th>{exit1 && <th title={t("det.col.exit1Title")}>{t("det.col.exit1")}</th>}<th>{t("det.col.held")}</th><th>{t("det.col.decision")}</th><th>{t("det.col.adopted")}</th></tr></thead>
    <tbody>{rows.map(r => <tr key={`${r.observation_day}/${r.instrument_id}`} className={r.outcome === "CANDIDATE" ? "strategy-row-candidate" : undefined}>
      <td>{r.observation_day}</td>
      <td><Instrument id={r.instrument_id} names={names} onSelect={onSelect} /></td>
      <td>{qualificationLabel(r.qualification)}</td>
      <td>{qualificationLabel(r.order_qualification)}</td>
      <td>{condition(r.filter)}</td>
      <td>{score(r.entry)}</td>
      {selection && <td>{condition(r.selection ?? null)}</td>}
      <td>{condition(r.exit)}</td>
      {exit1 && <td>{condition(r.exit1 ?? null)}</td>}
      <td>{held(r)}</td>
      <td>{outcomeLabel(r.outcome)} <small>{r.outcome}</small></td>
      <td>{r.adopted ? t("det.adopted.yes") : t("det.adopted.no")}</td>
    </tr>)}</tbody>
  </table></div>;
}

/** Buys of a day with a volume: the shares wanted, filled, the day's volume and the share of it. Facts only: no verdict on a ratio. */
function VolumeLimits({ page, pick }: { page: DetailPage<"volume_limits">; pick: (id: string) => ReactNode }) {
  useLang();
  if (page.recorded === false) return <p className="muted">{t("det.vol.none")}</p>;
  const priced = page.rows.some(r => r.fill_price !== undefined);
  return <div className="asset-scroll">
    <p className="muted">{t("det.vol.note")}</p>
    <table className="strategy-table"><thead><tr><th>{t("det.col.fillDay")}</th><th>{t("det.col.instrument")}</th><th className="num">{t("det.col.volume")}</th><th className="num">{t("det.col.qtyBefore")}</th><th className="num">{t("det.col.qtyFilled")}</th><th className="num">{t("det.col.qtyRatio")}</th><th className="num">{t("det.col.qtyCut")}</th>{priced && <th className="num">{t("det.col.amountCut")}</th>}</tr></thead>
      <tbody>{page.rows.map(r => {
        const cut = r.quantity_before - r.quantity_filled;
        return <tr key={r.order_id}><td>{dayOf(r.day)}</td><td>{pick(r.instrument_id)}</td>
          <td className="num">{shares(r.session_volume)}</td>
          <td className="num">{shares(r.quantity_before)}</td>
          <td className="num">{r.quantity_filled === 0 ? t("det.vol.skipped") : shares(r.quantity_filled)}</td>
          <td className="num">{r.session_volume > 0 ? percent(r.quantity_filled / r.session_volume) : "—"}</td>
          <td className="num">{cut > 0 ? shares(cut) : t("det.none")}</td>
          {priced && <td className="num">{cut <= 0 ? "—" : r.fill_price === null || r.fill_price === undefined ? t("det.vol.noPrice") : yenText(cut * r.fill_price)}</td>}
        </tr>;
      })}</tbody></table>
  </div>;
}

/** A column heading: a button that sorts the table by its column when the column can be sorted (`key`). */
type Head = (label: string, key?: string, num?: boolean) => ReactNode;
const plainHead: Head = (label, _key, num) => <th className={num ? "num" : undefined}>{label}</th>;

/** `sortKey`: the column the table is sorted by, kept on show even when its page has nothing in it (sorted by tax, a page of
 * untaxed rows dropped the tax column and its ▲ with it). */
function Rows({ page, names, onSelect, head = plainHead, sortKey }: { page: DetailPage<DetailKind>; names: Map<string, string>; onSelect: (id: string) => void; head?: Head; sortKey?: string }): ReactNode {
  useLang();
  const pick = (id: string) => <Instrument id={id} names={names} onSelect={onSelect} />;
  switch (page.kind) {
    case "decisions":
      return <DecisionTable rows={(page as DetailPage<"decisions">).rows} names={names} onSelect={onSelect} />;
    case "trades": {
      const taxed = sortKey === "tax" || (page as DetailPage<"trades">).rows.some(f => f.tax);
      const charged = (page as DetailPage<"trades">).rows.some(f => f.interest);
      return <div className="asset-scroll"><table className="strategy-table"><thead><tr>{head(t("det.col.fillOpen"), "fill_time")}{head(t("det.col.instrument"), "instrument_id")}{head(t("det.col.side"))}{head(t("det.col.quantity"), undefined, true)}{head(t("det.col.fillPrice"), "price", true)}{head(t("det.col.commission"), undefined, true)}{taxed && head(t("det.col.tax"), "tax", true)}{charged && head(t("det.col.interest"), undefined, true)}</tr></thead>
        <tbody>{(page as DetailPage<"trades">).rows.map(f => <tr key={`${f.order_id}`}><td>{dayOf(f.fill_time)}</td><td>{pick(f.instrument_id)}</td><td>{f.quantity > 0 ? t("det.buy") : t("det.sell")}</td><td className="num">{shares(Math.abs(f.quantity))}</td><td className="num">{yen(f.price)}</td><td className="num">{yen(f.cost - (f.tax ?? 0))}</td>{taxed && <td className="num">{yen(f.tax ?? 0)}</td>}{charged && <td className="num">{f.interest ? yen(f.interest) : "—"}</td>}</tr>)}</tbody></table>
        {(page as DetailPage<"trades">).rows.some(f => (f.tax ?? 0) < 0) && <p className="muted">{t("det.tax.refund")}</p>}</div>;
    }
    case "orders":
      return <div className="asset-scroll"><table className="strategy-table"><thead><tr>{head(t("det.col.order"), "order_id")}{head(t("det.col.instrument"), "instrument_id")}{head(t("det.col.decisionDay"), "decision_time")}{head(t("det.col.resolved"), "resolution_time")}{head(t("det.col.direction"), "direction")}{head(t("det.col.rank"), "priority")}{head(t("det.col.reason"), "reason")}{head(t("det.col.status"), "status")}{head(t("det.col.cash"), "cash_before")}</tr></thead>
        <tbody>{(page as DetailPage<"orders">).rows.map(o => <tr key={o.order_id}><td>{o.order_id}</td><td>{pick(o.instrument_id)}</td><td>{dayOf(o.decision_time)}</td><td>{dayOf(o.resolution_time)}</td><td>{o.direction === "BUY" ? t("det.buy") : t("det.sell")}</td><td>{o.priority ?? "—"}</td><td>{orderReasonLabel(o.reason)}</td><td>{orderStatusLabel(o.status)}</td><td>{o.cash_before === null ? "—" : `${yen(o.cash_before)} → ${yen(o.cash_after ?? 0)}`}</td></tr>)}</tbody></table></div>;
    case "contributions":
      return <div className="asset-scroll"><table className="strategy-table"><thead><tr><th>{t("det.col.asOf")}</th><th>{t("det.col.instrument")}</th><th>{t("det.col.quantityChange")}</th><th className="num">{t("det.col.holdingChange")}</th><th className="num">{t("det.col.tradingCash")}</th><th className="num">{t("det.col.costTax")}</th><th className="num">{t("det.col.contribution")}</th><th className="num">{t("det.col.totalChange")}</th></tr></thead>
        <tbody>{(page as DetailPage<"contributions">).rows.map(c => <tr key={`${c.as_of}/${c.instrument_id}`}><td>{dayOf(c.as_of)}</td><td>{pick(c.instrument_id)}</td><td>{yen(c.quantity_before)} → {yen(c.quantity_after)}</td><td className="num">{yen(c.holding_value_change)}</td><td className="num">{yen(c.trading_cashflow)}</td><td className="num">{yen(c.cost)}</td><td className="num">{yen(c.contribution)}</td><td className="num">{yen(c.total_change)}</td></tr>)}</tbody></table></div>;
    case "instruments":
      return <div className="asset-scroll"><table className="strategy-table"><thead><tr>{head(t("det.col.instrument"), "instrument_id")}{head(t("det.col.contribution"), "contribution", true)}{head(t("det.col.holdingChange"), "holding_value_change", true)}{head(t("det.col.tradingCash"), "trading_cashflow", true)}{head(t("det.col.costTax"), "cost", true)}{head(t("det.col.fills"), "buys")}{head(t("det.col.quantityEnd"), "quantity_after", true)}</tr></thead>
        <tbody>{(page as DetailPage<"instruments">).rows.map(r => <tr key={r.instrument_id}><td>{pick(r.instrument_id)}</td><td className="num">{yen(r.contribution)}</td><td className="num">{yen(r.holding_value_change)}</td><td className="num">{yen(r.trading_cashflow)}</td><td className="num">{yen(r.cost)}</td><td>{t("det.buysSells", { buys: r.buys, sells: r.sells })}</td><td className="num">{yen(r.quantity_after)}</td></tr>)}</tbody></table></div>;
    case "volume_limits":
      return <VolumeLimits page={page as DetailPage<"volume_limits">} pick={pick} />;
    case "holdings":
      return <div className="asset-scroll"><table className="strategy-table"><thead><tr>{head(t("det.col.asOf"), "as_of")}{head(t("det.col.instrument"), "instrument_id")}{head(t("det.col.quantity"), "quantity", true)}{head(t("det.col.closeUsed"), "price", true)}{head(t("det.col.marketValue"), "market_value", true)}</tr></thead>
        <tbody>{(page as DetailPage<"holdings">).rows.map(h => <tr key={`${h.as_of}/${h.instrument_id}`}><td>{dayOf(h.as_of)}</td><td>{pick(h.instrument_id)}</td><td className="num">{shares(h.quantity)}</td><td className="num">{yen(h.price)}</td><td className="num">{yen(h.market_value)}</td></tr>)}</tbody></table></div>;
  }
}

/**
 * The detail tables of one result (strategy.md §3.3): 50 rows a page, read from the
 * Preview's temporary area. A change of table, filter or page drops the older answer.
 */
export function StrategyDetails({ result, period, names, onSelectInstrument, onExpired }: {
  result: ResultRef;
  period: { from: string; to: string };
  /** Instrument names by id (the Preview context's latest classification). */
  names: Map<string, string>;
  onSelectInstrument: (id: string) => void;
  onExpired: (message: string) => void;
}) {
  useLang();
  const [kind, setKind] = useState<DetailKind>("trades");
  // The order the reader picked by a column heading (the Service sorts every row under the filter); none: the table's own order.
  const [sorted, setSort] = useState<DetailSort & { label: string }>();
  const sort: DetailSort | undefined = sorted && { key: sorted.key, ...(sorted.desc ? { desc: true } : {}) };
  const [filter, setFilter] = useState<DetailFilter>({});
  const [page, setPage] = useState(0);
  const [shown, setShown] = useState<{ key: string; page?: DetailPage<DetailKind>; error?: string }>();
  const key = JSON.stringify([result, kind, filter, page, sort]);
  useEffect(() => {
    const controller = new AbortController();
    strategyApi.details(result, kind, filter, page, controller.signal, sort ? { sort } : {})
      .then(value => { if (!controller.signal.aborted) setShown({ key, page: value }); })
      .catch(e => {
        if (controller.signal.aborted) return;
        setShown({ key, error: messageOf(e) });
        if (e instanceof ApiError && e.code === "PREVIEW_EXPIRED") onExpired(messageOf(e));
      });
    return () => controller.abort();
  }, [key]);
  const current = shown?.key === key ? shown : undefined;
  // The CSV reads every row under the filter; a change of table or filter stops it.
  const [csv, setCsv] = useState<{ key: string; text: string; error?: boolean }>();
  const csvKey = JSON.stringify([result, kind, filter, sort]);
  const csvAbort = useRef<AbortController | undefined>(undefined);
  useEffect(() => () => csvAbort.current?.abort(), [csvKey]);
  const writeCsv = async () => {
    if (kind === "decisions") return;
    csvAbort.current?.abort();
    const controller = new AbortController();
    csvAbort.current = controller;
    setCsv({ key: csvKey, text: t("det.loading") });
    try {
      const rows = await readAllRows(result, kind as CsvKind, filter, (read, all) => setCsv({ key: csvKey, text: t("det.csv.progress", { read, all }) }), controller.signal, sort);
      if (controller.signal.aborted) return;
      // The file name is ASCII: a browser may drop a Japanese one and save the file as "download".
      saveCsv(`quantsdig-${kind}-${filter.from ?? period.from}-${filter.to ?? period.to}.csv`, toCsv(kind as CsvKind, rows, names));
      setCsv({ key: csvKey, text: t("det.csv.done", { n: rows.length }) });
    } catch (e) {
      if (controller.signal.aborted) return;
      setCsv({ key: csvKey, text: e instanceof RangeError ? e.message : messageOf(e), error: true });
    }
  };
  const csvNow = csv?.key === csvKey ? csv : undefined;
  // A heading pressed once sorts up, again down, a third time back to the table's own order.
  const head: Head = (label, column, num) => {
    if (!column || !SORTABLE.has(kind)) return plainHead(label, column, num);
    const on = sort?.key === column;
    const next = !on ? { key: column, label } : !sort!.desc ? { key: column, desc: true, label } : undefined;
    return <th className={num ? "num" : undefined} aria-sort={on ? (sort!.desc ? "descending" : "ascending") : undefined}>
      <button type="button" className="details-sort" onClick={() => { setSort(next); setPage(0); }}
        title={!on ? t("det.sort.asc") : !sort!.desc ? t("det.sort.desc") : t("det.sort.reset")}
        data-order={on ? (sort!.desc ? "desc" : "asc") : "none"}>{label}</button></th>;
  };
  const edit = (next: DetailFilter) => { setFilter(f => ({ ...f, ...next })); setPage(0); };
  const total = current?.page?.total ?? 0;
  const pages = Math.max(1, Math.ceil(total / 50));
  const pager = (where: string) => <div className="feature-actions" role="group" aria-label={t("det.pager.aria", { where })}>
    <button type="button" className="secondary" disabled={page === 0} onClick={() => setPage(p => p - 1)}>{t("det.pager.prev")}</button>
    <span className="muted">{t("det.pager.page", { page: page + 1, pages })}</span>
    <button type="button" className="secondary" disabled={page + 1 >= pages} onClick={() => setPage(p => p + 1)}>{t("det.pager.next")}</button>
  </div>;
  return <section className="strategy-details" aria-label={t("det.title")}>
    <h3>{t("det.title")}</h3>
    <div className="strategy-tabs" role="tablist" aria-label={t("det.aria.kinds")}>
      {KINDS.filter(k => k.kind !== "volume_limits" || "preview_id" in result).map(k => <button key={k.kind} type="button" role="tab" aria-selected={kind === k.kind}
        className={kind === k.kind ? undefined : "secondary"} onClick={() => { setKind(k.kind); setPage(0); setSort(undefined); }}>{t(k.label)}</button>)}
    </div>
    <div className="strategy-filters">
      <label>{t("det.filter.from")}<input type="date" aria-label={t("det.filter.fromAria")} min={period.from} max={period.to} value={filter.from ?? period.from} onChange={e => edit({ from: e.target.value || undefined })} /></label>
      <label>{t("det.filter.to")}<input type="date" aria-label={t("det.filter.toAria")} min={period.from} max={period.to} value={filter.to ?? period.to} onChange={e => edit({ to: e.target.value || undefined })} /></label>
      <label>{t("det.col.instrument")}<input aria-label={t("det.filter.instrumentAria")} placeholder={t("det.filter.instrumentExample")} value={filter.instrument_id ? instrumentCode(filter.instrument_id) : ""} onChange={e => edit({ instrument_id: instrumentIdOf(e.target.value.trim()) || undefined })} /></label>
      {kind === "decisions" && <label>{t("det.col.decision")}<select aria-label={t("det.col.decision")} value={filter.outcome ?? ""} onChange={e => edit({ outcome: e.target.value || undefined })}>
        <option value="">{t("det.filter.all")}</option>{OUTCOME_FILTER.map(o => <option key={o} value={o}>{outcomeLabel(o)}</option>)}
      </select></label>}
      {kind === "orders" && <label>{t("det.filter.orderStatus")}<select aria-label={t("det.filter.orderStatus")} value={filter.status ?? ""} onChange={e => edit({ status: e.target.value || undefined })}>
        <option value="">{t("det.filter.all")}</option>{["FILLED", "REJECTED", "UNFILLED", "CANCELLED"].map(s => <option key={s} value={s}>{orderStatusLabel(s)}</option>)}
      </select></label>}
    </div>
    {!current && <p role="status" className="muted">{t("det.loading")}</p>}
    {current?.error && <p role="alert">{current.error}</p>}
    {current?.page && <>
      <p className="muted">{t("det.range", { total, from: total ? page * 50 + 1 : 0, to: page * 50 + current.page.rows.length })}{kind === "decisions" ? t("det.note.decisions") : ""}{sorted ? t("det.note.sorted", { label: sorted.label, order: t(orderWords(sorted.key)[sorted.desc ? 1 : 0]) }) : kind === "instruments" ? t("det.note.instruments") : ""}</p>
      {kind !== "decisions" && total > 0 && <div className="feature-actions details-csv">
        <button type="button" className="secondary" onClick={() => void writeCsv()}>{t("det.csv.make", { total })}</button>
        {csvNow && <span className="muted" role={csvNow.error ? "alert" : "status"}>{csvNow.text}</span>}
      </div>}
      {kind === "instruments" && current.page.total_change !== undefined && <p className="muted">{t("det.totalChange", { change: yenText(current.page.total_change), adjust: yenText(current.page.cash_adjustment ?? 0) })}</p>}
      {/* 50 rows are several screens on a phone: the pages can be turned above the table as well. */}
      {pages > 1 && pager(t("det.pager.above"))}
      {current.page.rows.length > 0 || current.page.recorded === false ? <Rows page={current.page} names={names} onSelect={onSelectInstrument} head={head} sortKey={sorted?.key} /> : <p>{t("det.empty")}</p>}
      {pager(t("det.pager.below"))}
    </>}
  </section>;
}

/** `undetermined`: the sell that ends it is after the last decision the screen has (see `holdingBands`). */
export type HoldingBand = { from: string; to: string; held: boolean; undetermined?: boolean };

/**
 * The holding periods of one instrument from its fills: from the buy fill day that opens a
 * position to the next sell fill day (an Exit sells the whole quantity, so a sell closes it
 * even when a split changed the share count), or to `periodTo` when still held at the end.
 * A buy while holding extends the same period, and so does the sell of an exit1's first
 * stage, or of a later one (exit2〜exit4, a part of the lots): the first sell fill after a decision day in `stage1Days`.
 * `decidedUntil`: the last day the decisions run to when they stop at a count (the screen has the first
 * 1,024 of an instrument); a sell after it cannot be told as a first stage or the whole, so the band
 * ends at that sell, marked `undetermined`, and nothing after it is drawn.
 */
export function holdingBands(fills: FillRow[], periodTo: string, stage1Days: string[] = [], decidedUntil?: string): HoldingBand[] {
  const ordered = [...fills].sort((a, b) => a.fill_time.localeCompare(b.fill_time) || a.order_id - b.order_id);
  const stages = [...stage1Days].sort();
  const bands: HoldingBand[] = [];
  let open: string | undefined;
  let lastSell = "";
  for (const f of ordered) {
    const day = dayOf(f.fill_time);
    if (f.quantity > 0) open ??= day;
    else if (f.quantity < 0 && open !== undefined) {
      if (decidedUntil !== undefined && day > decidedUntil) {
        bands.push({ from: open, to: day, held: false, undetermined: true });
        return bands;
      }
      const stage = stages.filter(d => d < day).pop();
      const partial = stage !== undefined && stage >= open && stage > lastSell;
      lastSell = day;
      if (partial) continue;
      bands.push({ from: open, to: day, held: false });
      open = undefined;
    }
  }
  if (open !== undefined) bands.push({ from: open, to: periodTo > open ? periodTo : open, held: true });
  return bands;
}

/** A move as a signed percentage with one decimal. */
const signedPercent = (change: number) => { const move = Math.round(change * 1000) / 1000; return `${move > 0 ? "+" : ""}${(move * 100).toFixed(1)}%`; };

/**
 * Each trade of one instrument as the bands of the price chart, as the screen of one instrument in a
 * trace draws them (one band per sale, a half sale and the rest on the same buy price; a trade still held is valued at
 * the last close of the period): from the buy fill day to the sale, the buy price the quantity-weighted mean of the buy fills
 * until then, the sale price the sale's fill, both as they filled (the chart's prices are not adjusted for splits). A trade that
 * has a split between its buy and its sale has no result (the prices are on two scales, and nothing is made up): its band is told by
 * `strategy-trade-split` and says so. Fees and tax are not in the prices. A trade still held ends its band at the period's
 * last day (`periodTo`), valued at the last close the prices have up to it. `decidedUntil` is as in `holdingBands`: the first sale after it
 * is a band of its own (`undetermined`, grey, says it cannot be told as a part or the whole) and the trade is drawn no further.
 */
export function tradeBandsOf(fills: FillRow[], periodTo: string, stage1Days: string[], splits: { day: string }[], prices: { day: string; close: number }[], decidedUntil?: string): TradeBand[] {
  const ordered = [...fills].sort((a, b) => a.fill_time.localeCompare(b.fill_time) || a.order_id - b.order_id);
  const stages = [...stage1Days].sort();
  const splitBetween = (from: string, to: string) => splits.some(sp => sp.day > from && sp.day <= to);
  const bands: TradeBand[] = [];
  const add = (trade: number, from: string, to: string, buy: number, sell: number, tag: "" | "partial" | "open", kind: MessageKey, open: boolean, valuedOn = to, undetermined = false) => {
    const text = tag === "partial" ? t("det.band.partialPrefix") : tag === "open" ? t("det.band.openPrefix") : "";
    const split = splitBetween(from, to);
    const change = sell / buy - 1;
    bands.push({
      trade, from, to, buy, sell, className: split ? "strategy-trade-split" : undetermined ? "strategy-trade-undetermined" : shadeClass(change), open: open || undefined, undetermined: undetermined || undefined,
      row: bands.filter(b => b.trade === trade).length,
      text: split ? `${text}${t("det.band.split")}` : undetermined ? t("det.band.undetermined") : `${text}${signedPercent(change)}`.trim(),
      label: t("det.band.label", {
        kind: t(kind), from, to, buy: number(buy),
        word: open ? (valuedOn === to ? t("det.band.endClose") : t("det.band.dayClose", { day: valuedOn })) : t("det.band.sellPrice"),
        sell: number(sell),
        tail: split ? t("det.band.splitNoPnl") : t("det.band.pnl", { pct: signedPercent(change) }),
        note: undetermined ? t("det.band.cut") : "",
      }),
    });
  };
  let trade = -1;
  let open: { from: string; qty: number; cost: number; lastSell: string } | undefined;
  for (const f of ordered) {
    const day = dayOf(f.fill_time);
    if (f.quantity > 0) {
      if (!open) { trade++; open = { from: day, qty: 0, cost: 0, lastSell: "" }; }
      open.qty += f.quantity;
      open.cost += f.quantity * f.price;
    } else if (f.quantity < 0 && open) {
      if (decidedUntil !== undefined && day > decidedUntil) {
        add(trade, open.from, day, open.cost / open.qty, f.price, "", keyOf("det.band.sellUnknown"), false, day, true);
        return bands;
      }
      const stage = stages.filter(d => d < day).pop();
      const partial = stage !== undefined && stage >= open.from && stage > open.lastSell;
      open.lastSell = day;
      add(trade, open.from, day, open.cost / open.qty, f.price, partial ? "partial" : "", partial ? keyOf("det.band.partialSell") : keyOf("det.band.sell"), false);
      if (!partial) open = undefined;
    }
  }
  if (open) {
    const last = prices.filter(p => p.day <= periodTo && p.day >= open!.from).at(-1);
    if (last) add(trade, open.from, periodTo, open.cost / open.qty, last.close, "open", keyOf("det.band.open"), true, last.day);
  }
  return bands;
}

const SHOWN_BANDS = 5;

/** One instrument's decisions, fills and closes around the period (display only). */
export function InstrumentPanel({ result, instrumentId, onExpired, onClose }: {
  result: ResultRef;
  instrumentId: string;
  onExpired: (message: string) => void;
  onClose: () => void;
}) {
  useLang();
  const [shown, setShown] = useState<{ key: string; view?: InstrumentView; error?: string }>();
  const [page, setPage] = useState(0);
  const key = JSON.stringify([result, instrumentId]);
  useEffect(() => {
    const controller = new AbortController();
    setPage(0);
    strategyApi.instrument(result, instrumentId, controller.signal)
      .then(view => { if (!controller.signal.aborted) setShown({ key, view }); })
      .catch(e => {
        if (controller.signal.aborted) return;
        setShown({ key, error: messageOf(e) });
        if (e instanceof ApiError && e.code === "PREVIEW_EXPIRED") onExpired(messageOf(e));
      });
    return () => controller.abort();
  }, [key]);
  const current = shown?.key === key ? shown : undefined;
  const view = current?.view;
  const marks: ChartMark[] = view ? [
    ...view.fills.map(f => ({ day: dayOf(f.fill_time), kind: f.quantity > 0 ? "buy" as const : "sell" as const,
      label: t("det.mark.fill", { day: dayOf(f.fill_time), side: f.quantity > 0 ? t("det.buy") : t("det.sell"), shares: shares(Math.abs(f.quantity)), price: yen(f.price) }) })),
    ...view.decisions.filter(d => d.outcome === "CANDIDATE").map(d => ({ day: d.observation_day, kind: "entry" as const,
      label: t("det.mark.entry", { day: d.observation_day, score: number(d.entry.value) }) })),
    ...view.decisions.filter(d => d.exit.value === 1).map(d => ({ day: d.observation_day, kind: "exit" as const,
      label: t(d.held ? keyOf("det.mark.exitHeld") : keyOf("det.mark.exitNone"), { day: d.observation_day }) })),
  ] : [];
  const prices = view?.prices ?? [];
  const stage1Days = view ? partialSellDays(view.decisions) : [];
  // The decisions stop at a count (the first 1,024 days): a sale after the last of them cannot be told as a part or the whole.
  const decidedUntil = view?.decisions_truncated ? view.decisions.at(-1)?.observation_day : undefined;
  const holdings = view ? holdingBands(view.fills, view.period.to, stage1Days, decidedUntil) : [];
  const trades = view ? tradeBandsOf(view.fills, view.period.to, stage1Days, view.splits, prices, decidedUntil) : [];
  const bandText = (b: HoldingBand) => t("det.hold.range", { from: b.from, to: b.undetermined ? t("det.hold.undetermined", { to: b.to }) : b.held ? t("det.hold.open") : b.to });
  const splits = (view?.splits ?? []).map(sp => ({ day: sp.day,
    label: t("det.split.label", { day: sp.day, factor: number(sp.factor) }) }));
  const noNames = new Map<string, string>();
  return <section className="strategy-instrument" aria-label={t("det.panel.aria")}>
    <div className="section-heading">
      <h3>{view ? t("det.panel.title", { name: view.name ?? instrumentId, code: view.code ?? instrumentId }) : instrumentId}</h3>
      <button type="button" className="secondary" onClick={onClose}>{t("det.panel.close")}</button>
    </div>
    {!current && <p role="status" className="muted">{t("det.loading")}</p>}
    {current?.error && <p role="alert">{current.error}</p>}
    {view && <>
      {prices.length > 0 ? <TimeChart title={t("det.chart.title")} from={prices[0].day} to={prices[prices.length - 1].day}
        series={[{ label: t("det.chart.close"), className: "strategy-line-price", points: prices.map(p => ({ day: p.day, value: p.close })), candles: prices }]}
        marks={marks} guides={[view.period.from, view.period.to]} events={splits}
        trades={trades} /> : <p>{t("det.chart.noPrices")}</p>}
      {prices.length > 0 && <details className="strategy-chart-note"><summary>{t("det.chart.how")}</summary><p className="muted">{t("det.chart.legend", { periods: holdings.length
        ? (holdings.length > SHOWN_BANDS ? t("det.chart.periodsMore", { list: holdings.slice(0, SHOWN_BANDS).map(bandText).join(t("det.sep")), n: holdings.length - SHOWN_BANDS }) : holdings.map(bandText).join(t("det.sep")))
        : t("det.chart.noHolding") })}</p>
      <p className="muted">{tn(keyOf("det.chart.note"), { split: <span className="strategy-split-legend">{t("det.chart.splitLegend")}</span> })}</p></details>}
      {holdings.some(b => b.undetermined) && <p role="note">{t("det.cut.note", { day: decidedUntil ?? "" })}</p>}
      {splits.length > 0 && <p role="note">{tn(keyOf("det.split.note"), { list: view.splits.map(sp => t("det.split.item", { day: sp.day, factor: number(sp.factor) })).join(t("det.sep")), code: <code>adj_close</code> })}</p>}
      <h4>{t(view.decisions_truncated ? keyOf("det.panel.decisionsCut") : keyOf("det.panel.decisions"), { n: view.decisions.length })}</h4>
      <DecisionTable rows={view.decisions.slice(page * 50, page * 50 + 50)} names={noNames} />
      {view.decisions.length > 50 && <div className="feature-actions">
        <button type="button" className="secondary" disabled={page === 0} onClick={() => setPage(p => p - 1)}>{t("det.pager.prev")}</button>
        <span className="muted">{t("det.pager.page", { page: page + 1, pages: Math.ceil(view.decisions.length / 50) })}</span>
        <button type="button" className="secondary" disabled={(page + 1) * 50 >= view.decisions.length} onClick={() => setPage(p => p + 1)}>{t("det.pager.next")}</button>
      </div>}
    </>}
  </section>;
}
