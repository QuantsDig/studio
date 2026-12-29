import { useEffect, useMemo, useState } from "react";
import { earningsApi, liveReportApi, strategyApi, type EarningsCalendar, type EarningsEvent, type InstrumentView, type LiveReportData, type OpenOrder, type ReportNotice, type ReportOperation, type ReportOrder } from "./api";
import { OrdersTable } from "./Operations";
import { Link } from "./nav";
import { names, messageOf, useContext } from "./previewSupport";
import { TimeChart, type ChartMark } from "./StrategyChart";
import { dayOf, instrumentCode, orderReasonLabel, percent, yen } from "./strategyLabels";
import { ReportFx } from "./ReportFx";
import { ReportProposals } from "./ReportProposals";
import "./features.css";
import "./strategies.css";
import "./report.css";

/** How many trading days of candles each chart shows (the chart's own range menu still zooms and pans). */
export const CHART_DAYS = 120;
/** Charts drawn at once for one operation; the rest open on a button (each is one request). */
export const CHARTS_AT_ONCE = 8;

/** The instruments of the orders, once each, in the table's order. */
export function orderedInstruments(orders: OpenOrder[]): { instrument_id: string; orders: OpenOrder[] }[] {
  const by = new Map<string, OpenOrder[]>();
  for (const o of orders) by.set(o.instrument_id, [...(by.get(o.instrument_id) ?? []), o]);
  return [...by].map(([instrument_id, list]) => ({ instrument_id, orders: list }));
}

/** One line per order of an instrument: what is asked, as the table says it. */
export function orderLine(o: OpenOrder): string {
  const side = o.direction === "BUY" ? "買い" : "売り";
  const quantity = o.estimated_quantity === null ? "株数なし" : `${yen(o.estimated_quantity)}株`;
  const price = o.estimated_price === null ? "" : `・概算 ${yen(o.estimated_price)}円`;
  return `${side} ${quantity}（${orderReasonLabel(o.reason)}）${price}`;
}

/** The candles of an instrument with an operation's own fills and dashed estimated prices (display only: the chart is for looking back, nothing here decides an order). */
export function InstrumentCandles({ operationId, instrumentId, estimates }: { operationId: string; instrumentId: string; estimates: number[] }) {
  const [shown, setShown] = useState<{ view?: InstrumentView; error?: string }>();
  useEffect(() => {
    const controller = new AbortController();
    strategyApi.instrument({ operation_id: operationId }, instrumentId, controller.signal)
      .then(view => { if (!controller.signal.aborted) setShown({ view }); })
      .catch(e => { if (!controller.signal.aborted) setShown({ error: messageOf(e) }); });
    return () => controller.abort();
  }, [operationId, instrumentId]);
  if (!shown) return <p className="muted" role="status">チャートを読み込んでいます…</p>;
  if (shown.error || !shown.view) return <p role="alert">チャートを読めませんでした: {shown.error}</p>;
  const view = shown.view;
  const prices = view.prices.slice(-CHART_DAYS);
  if (prices.length === 0) return <p className="muted">この銘柄の価格の行がありません。</p>;
  const first = prices[0].day;
  const marks: ChartMark[] = view.fills.filter(f => dayOf(f.fill_time) >= first).map(f => ({
    day: dayOf(f.fill_time), kind: f.quantity > 0 ? "buy" as const : "sell" as const,
    label: `${dayOf(f.fill_time)} ${f.quantity > 0 ? "買い" : "売り"} ${yen(Math.abs(f.quantity))}株 × ${yen(f.price)}（この運用の約定）`,
  }));
  return <>
    <TimeChart title={`株価（分割調整済み、${prices.at(-1)!.day} まで）`} from={first} to={prices.at(-1)!.day}
      series={[{ label: "終値", className: "strategy-line-price", points: prices.map(p => ({ day: p.day, value: p.close })), candles: prices }]}
      marks={marks} hlines={estimates} ranges={false} height={200} />
    <p className="muted">破線は注文の概算価格（{prices.at(-1)!.day} の終値＋slippage）。丸印はこの運用の約定です。</p>
  </>;
}

function OrderChart({ operationId, instrumentId, orders, name }: { operationId: string; instrumentId: string; orders: OpenOrder[]; name?: string }) {
  const code = instrumentCode(instrumentId);
  return <div className="report-chart">
    <h3>{code}{name && <small className="strategy-name">{name}</small>}</h3>
    <ul className="report-order-lines">{orders.map(o => <li key={o.order_id}>{orderLine(o)}</li>)}</ul>
    <InstrumentCandles operationId={operationId} instrumentId={instrumentId} estimates={orders.flatMap(o => o.estimated_price === null ? [] : [o.estimated_price])} />
  </div>;
}

/** The report's orders as the operation's page has them (the read gives the side by the list it is in). */
export const asOpen = (orders: ReportOrder[] | null, direction: "BUY" | "SELL", day: string | null): OpenOrder[] =>
  (orders ?? []).map(o => ({ ...o, direction, decision_time: day ?? "" }));

/** What a notice says, in one line (facts of the read; no verdict). */
export function noticeLine(n: ReportNotice, nameOf: (id: string) => string, operationName: (id: string) => string): { tag: string; text: string; href?: string } {
  const op = "operation_id" in n && n.operation_id ? n.operation_id : "";
  const href = op ? `/operations/${encodeURIComponent(op)}` : undefined;
  const who = op ? `運用「${operationName(op)}」` : "";
  switch (n.kind) {
    case "DATA_BEHIND": { const d = n as Extract<ReportNotice, { kind: "DATA_BEHIND" }>;
      return { tag: "データ", text: `日足は ${d.data_last_day} までです（今日 ${d.today} まで暦日で${d.calendar_days}日、営業日で${d.sessions}日。夕方の取り込みの前は今日の分がまだありません）。`, href: "/setup" }; }
    case "OPERATION_STOPPED": { const d = n as Extract<ReportNotice, { kind: "OPERATION_STOPPED" }>;
      return { tag: "運用", text: `${who}は ${d.day} の前進で止まっています: ${d.message}（${d.code}）`, href }; }
    case "OPERATION_DEGRADED": { const d = n as Extract<ReportNotice, { kind: "OPERATION_DEGRADED" }>;
      return { tag: "運用", text: `${who}は、買いを出さずに進めた日が${d.days}日あります（${d.first_day === d.last_day ? d.first_day : `${d.first_day}〜${d.last_day}`}）。`, href }; }
    case "OPERATION_NOT_CURRENT": { const d = n as Extract<ReportNotice, { kind: "OPERATION_NOT_CURRENT" }>;
      return { tag: "運用", text: d.decision_day ? `${who}の最後の記録は ${d.decision_day} の判断です（日足の最後の日は ${d.data_last_day ?? "—"}）。` : `${who}は、まだ記録がありません。`, href }; }
    case "ORDER_WITHOUT_ESTIMATE": { const d = n as Extract<ReportNotice, { kind: "ORDER_WITHOUT_ESTIMATE" }>;
      const missing = [d.estimated_quantity === null && "株数", d.estimated_price === null && "価格"].filter(Boolean).join("と");
      return { tag: "注文", text: `${who}の ${instrumentCode(d.instrument_id)}${nameOf(d.instrument_id) ? `（${nameOf(d.instrument_id)}）` : ""} の${d.direction === "BUY" ? "買い" : "売り"}は、概算の${missing}がありません。`, href }; }
    case "LEDGER_CONVERSIONS_UNREADABLE":
      return { tag: "運用", text: `${who}の台帳の保有は出していません。分割・併合の換算に使うデータを読めませんでした。`, href };
    default: return { tag: "その他", text: `${who}${n.kind}`, href };
  }
}

/** 今日の注意: the read's facts, one line each with the page they come from. */
function Notices({ notices, nameOf, operationName }: { notices: ReportNotice[]; nameOf: (id: string) => string; operationName: (id: string) => string }) {
  return <section className="report-operation report-notices" aria-labelledby="report-notices">
    <h2 id="report-notices">今日の注意{notices.length > 0 ? `（${notices.length}件）` : ""}</h2>
    {notices.length === 0 ? <p>ありません。</p> : <ul className="report-attention">{notices.map((n, k) => {
      const line = noticeLine(n, nameOf, operationName);
      return <li key={k}><span className="report-tag">{line.tag}</span> {line.text}{line.href && <> <Link href={line.href}>開く</Link></>}</li>;
    })}</ul>}
  </section>;
}

/** The holdings of the operation's last record: what the sells come from. */
function Holdings({ holdings, nameMap }: { holdings: NonNullable<ReportOperation["holdings"]>; nameMap: Map<string, string> }) {
  if (holdings.length === 0) return <p>持っている銘柄はありません。</p>;
  return <div className="asset-scroll"><table className="strategy-table">
    <thead><tr><th>銘柄</th><th className="num">株数</th><th className="num">平均約定価格</th><th className="num">終値</th><th className="num">損益率</th><th className="num">保有日数（営業日）</th></tr></thead>
    <tbody>{holdings.map(h => <tr key={h.instrument_id}>
      <td><span title={h.instrument_id}>{instrumentCode(h.instrument_id)}</span>{nameMap.get(h.instrument_id) && <small className="strategy-name">{nameMap.get(h.instrument_id)}</small>}</td>
      <td className="num">{yen(h.quantity)}</td><td className="num">{yen(h.entry_price)}</td><td className="num">{yen(h.price)}</td>
      <td className="num">{h.entry_price > 0 ? percent(h.price / h.entry_price - 1) : "—"}</td><td className="num">{h.bars_held}</td>
    </tr>)}</tbody>
  </table></div>;
}

function OperationReport({ operation, nameMap }: { operation: ReportOperation; nameMap: Map<string, string> }) {
  const [all, setAll] = useState(false);
  const title = operation.name ?? operation.strategy_name;
  const head = <h2 id={`report-${operation.operation_id}`}><Link href={`/operations/${encodeURIComponent(operation.operation_id)}`}>{title}</Link></h2>;
  const meta = `${operation.operation_id}・${operation.strategy_name}（${operation.strategy_id}）・${operation.account.label}`;
  if (!operation.decision_day) return <section className="report-operation" aria-labelledby={`report-${operation.operation_id}`}>
    {head}<p className="muted">{meta}</p><p>まだ記録はありません。</p>
  </section>;
  const day = operation.decision_day;
  const orders = [...asOpen(operation.buys, "BUY", day), ...asOpen(operation.sells, "SELL", day)];
  const session = operation.execution?.session;
  const instruments = orderedInstruments(orders);
  const shown = all ? instruments : instruments.slice(0, CHARTS_AT_ONCE);
  return <section className="report-operation" aria-labelledby={`report-${operation.operation_id}`}>
    {head}
    <p className="muted">{meta}・{day} の判断</p>
    <h3>{session?.day ? `${session.day}${session.estimated ? "（推定）" : ""}の寄付きに出す注文` : "次の営業日の寄付きに出す注文"}</h3>
    {session?.estimated && <p className="muted report-note">日付は規則の暦で数えた次の営業日です（取引所の暦はデータの最後の日より先を持たないため推定）。株数・価格は前進の記録の概算です。</p>}
    <OrdersTable orders={orders} names={nameMap} />
    <h3>持っている銘柄（{day} の記録）</h3>
    <Holdings holdings={operation.holdings ?? []} nameMap={nameMap} />
    {instruments.length > 0 && <>
      <h3>注文の銘柄のチャート</h3>
      <div className="report-charts">
        {shown.map(i => <OrderChart key={i.instrument_id} operationId={operation.operation_id} instrumentId={i.instrument_id} orders={i.orders} name={nameMap.get(i.instrument_id)} />)}
      </div>
    </>}
    {!all && instruments.length > shown.length && <p><button type="button" className="secondary" onClick={() => setAll(true)}>残り {instruments.length - shown.length} 銘柄のチャートも出す</button></p>}
  </section>;
}

export const QUARTER_LABELS = { "1q": "第1四半期", "2q": "第2四半期", "3q": "第3四半期", fy: "本決算" } as const;
/** Rows of the market-wide list drawn at once. */
export const EARNINGS_ROWS_AT_ONCE = 200;

/** The instruments the report's operations hold or order, with which of the two (facts of the last record of each). */
export function interests(operations: ReportOperation[]): Map<string, { ordered: boolean; held: boolean }> {
  const by = new Map<string, { ordered: boolean; held: boolean }>();
  for (const o of operations) {
    for (const order of [...(o.buys ?? []), ...(o.sells ?? [])]) by.set(order.instrument_id, { held: false, ...by.get(order.instrument_id), ordered: true });
    for (const h of o.holdings ?? []) by.set(h.instrument_id, { ordered: false, ...by.get(h.instrument_id), held: true });
  }
  return by;
}

const tagText = (t?: { ordered: boolean; held: boolean }) => t ? [t.ordered && "注文あり", t.held && "保有中"].filter(Boolean).join("・") : "";

function EarningsTable({ events, tags, nameMap }: { events: EarningsEvent[]; tags?: Map<string, { ordered: boolean; held: boolean }>; nameMap: Map<string, string> }) {
  return <div className="asset-scroll"><table className="strategy-table">
    <thead><tr><th>予定日</th><th>銘柄</th><th>決算</th><th className="num">最後の日から（営業日）</th>{tags && <th>運用</th>}</tr></thead>
    <tbody>{events.map(e => <tr key={`${e.instrument_id}-${e.quarter}-${e.date}`}>
      <td>{e.date}</td>
      <td><span title={e.instrument_id}>{instrumentCode(e.instrument_id)}</span>{(e.name ?? nameMap.get(e.instrument_id)) && <small className="strategy-name">{e.name ?? nameMap.get(e.instrument_id)}</small>}</td>
      <td>{QUARTER_LABELS[e.quarter]}</td>
      <td className="num">{e.sessions_until ?? "—"}</td>
      {tags && <td>{tagText(tags.get(e.instrument_id)) || "—"}</td>}
    </tr>)}</tbody>
  </table></div>;
}

/** One line of what the dates are: the last day of the data they were published up to, and how far that is from today. */
export const calendarBasis = (c: EarningsCalendar) => c.data_last_day === null || c.from === null || c.to === null
  ? "日足がまだないので、予定日を数える基準の日がありません。データ設定で日足を取得すると出ます。"
  : `予定日は ${c.data_last_day} までに公表されたものです（今日の${c.days_before_today}日前）。${c.from} 〜 ${c.to} に入る分を出します。`;

/** The announced dates of the results in the coming month: first the instruments of the orders and holdings, then every instrument on request. */
function EarningsSection({ operations, nameMap }: { operations: ReportOperation[]; nameMap: Map<string, string> }) {
  const tags = useMemo(() => interests(operations), [operations]);
  const ids = useMemo(() => [...tags.keys()], [tags]);
  const [mine, setMine] = useState<{ calendar?: EarningsCalendar; error?: string }>();
  const [market, setMarket] = useState<{ calendar?: EarningsCalendar; error?: string }>();
  const [asked, setAsked] = useState(false);
  const [rows, setRows] = useState(EARNINGS_ROWS_AT_ONCE);
  useEffect(() => {
    const controller = new AbortController();
    earningsApi.calendar(ids.length ? { instruments: ids } : {}, controller.signal)
      .then(calendar => { if (!controller.signal.aborted) setMine({ calendar }); })
      .catch(e => { if (!controller.signal.aborted) setMine({ error: messageOf(e) }); });
    return () => controller.abort();
  }, [ids]);
  useEffect(() => {
    if (!asked) return;
    const controller = new AbortController();
    earningsApi.calendar({}, controller.signal)
      .then(calendar => { if (!controller.signal.aborted) setMarket({ calendar }); })
      .catch(e => { if (!controller.signal.aborted) setMarket({ error: messageOf(e) }); });
    return () => controller.abort();
  }, [asked]);
  const mineEvents = mine?.calendar?.events.filter(e => tags.has(e.instrument_id)) ?? [];
  const without = ids.filter(id => !mineEvents.some(e => e.instrument_id === id));
  return <section className="report-operation" aria-labelledby="report-earnings">
    <h2 id="report-earnings">決算発表の予定日（向こう約1か月）</h2>
    {mine?.error && <p role="alert">予定日を読めませんでした: {mine.error}</p>}
    {!mine && <p role="status">読み込んでいます…</p>}
    {mine?.calendar && <>
      <p className="muted">{calendarBasis(mine.calendar)}</p>
      {ids.length > 0 && <>
        <h3>注文・保有の銘柄</h3>
        {mineEvents.length > 0 ? <EarningsTable events={mineEvents} tags={tags} nameMap={nameMap} /> : <p>この期間に予定日のある銘柄はありません。</p>}
        {without.length > 0 && <p className="muted">この期間に予定日が公表されていない銘柄: {without.map(id => instrumentCode(id) + (nameMap.get(id) ? `（${nameMap.get(id)}）` : "")).join("・")}</p>}
      </>}
      <details onToggle={e => { if ((e.currentTarget as HTMLDetailsElement).open) setAsked(true); }}>
        <summary>全銘柄の予定日</summary>
        {asked && !market && <p role="status">読み込んでいます…</p>}
        {market?.error && <p role="alert">予定日を読めませんでした: {market.error}</p>}
        {market?.calendar && <>
          <p className="muted">{market.calendar.events.length}件。</p>
          <EarningsTable events={market.calendar.events.slice(0, rows)} tags={tags} nameMap={nameMap} />
          {market.calendar.events.length > rows && <p><button type="button" className="secondary" onClick={() => setRows(rows + EARNINGS_ROWS_AT_ONCE)}>さらに {Math.min(EARNINGS_ROWS_AT_ONCE, market.calendar.events.length - rows)} 件を出す</button></p>}
        </>}
      </details>
    </>}
  </section>;
}

/**
 * `/report`: what to do at the next open first, then what is held, then the dates around:
 * 今日の注意, each running operation's orders and holdings with a chart of each instrument, the dates of the results. One read
 * (`GET /api/live-report`, records only) beside the account's proposals and the dates of results. Facts only: no verdict.
 */
export default function LiveReport() {
  const [report, setReport] = useState<LiveReportData>();
  const [error, setError] = useState("");
  const context = useContext();
  const nameMap = useMemo(() => names(context), [context]);
  useEffect(() => {
    const controller = new AbortController();
    liveReportApi.get(controller.signal)
      .then(r => { if (!controller.signal.aborted) setReport(r); })
      .catch(e => { if (!controller.signal.aborted) setError(messageOf(e)); });
    return () => controller.abort();
  }, []);
  const operations = report?.operations;
  const operationName = (id: string) => { const o = operations?.find(x => x.operation_id === id); return o ? o.name ?? o.strategy_name : id; };
  const read = report ? new Date(report.frame.generated_at).toLocaleTimeString("ja-JP", { hour: "2-digit", minute: "2-digit" }) : "";
  return <div className="feature-page report-page">
    <h1>レポート</h1>
    <p className="muted">次の営業日の寄付きに出す注文と、持っている銘柄、その周りの事実（データ・運用の止まり・決算の予定日）です。上から順に見れば、注文を出すところまで行けるように並べています。</p>
    {report && <p className="muted report-freshness" role="note">日足: {report.frame.data_last_day ? `${report.frame.data_last_day} まで` : "まだありません"}・運用の記録: 夜の前進が残したもの・この画面: {read} に読んだもの</p>}
    {error && <p role="alert">{error}</p>}
    {!report && !error && <p role="status">読み込んでいます…</p>}
    {report && <Notices notices={report.notices} nameOf={id => nameMap.get(id) ?? ""} operationName={operationName} />}
    <ReportProposals names={nameMap} />
    {operations && operations.length === 0 && <p>日バッチの対象の運用はありません。<Link href="/operations">運用の一覧</Link></p>}
    {operations?.map(o => <OperationReport key={o.operation_id} operation={o} nameMap={nameMap} />)}
    {operations && <EarningsSection operations={operations} nameMap={nameMap} />}
    <ReportFx />
  </div>;
}
