import { useEffect, useState } from "react";
import { accountApi, fxOrdersApi, isBound, type FxBook, type FxBookPosition, type FxCloseBy } from "./api";
import { SHORT_NAME } from "./brand";
import { Link } from "./nav";
import { messageOf } from "./previewSupport";

/** The provider whose accounts take FX orders (the only one there is now). */
const PROVIDER = "gmo-fx";
const pairText = (p: string) => p.replace("_", "/");
const sideText = (s: string | null) => s === "BUY" ? "買い" : s === "SELL" ? "売り" : "—";
/** A time in JST to the minute: 12/07 13:05. */
export const minuteText = (ms: number | null | undefined) => ms === null || ms === undefined ? "—"
  : new Date(ms).toLocaleString("ja-JP", { timeZone: "Asia/Tokyo", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" });
const strategyText = (s: { id: string; version: number } | null) => s ? `${s.id} 版${s.version}` : "";

/** Who opened a position: 自動 s47 版4・手動・QuantsDigの外 (by the ledgers, live.md §7). */
export const originWord = (p: Pick<FxBookPosition, "origin" | "strategy">) =>
  p.origin === "auto" ? `自動${p.strategy ? ` ${strategyText(p.strategy)}` : ""}` : p.origin === "manual" ? "手動" : `${SHORT_NAME}の外`;
/** Who watches for its end. */
const keeperWord = (k: FxBookPosition["keeper"]) => k === "strategy" ? "Strategy の式" : k === "person" ? "本人" : "—";
/** How a close was made (預けた損切りと利確のどちらかは分けない). */
export const CLOSE_WORDS: Record<FxCloseBy, string> = { RULE: "式の決済", PERSON: "画面で決済", RESTING: "預けた損切り・利確", OUTSIDE: `${SHORT_NAME}の外の注文` };
/** The way a binding runs now (半自動 is not here yet: its switch waits for the user's leave). */
const MODE_WORDS = { auto: "全自動", manual: "手動" } as const;

const signed = (v: string | null) => { if (v === null) return "—"; const n = Number(v); return n > 0 ? `+${v}` : v; };
const sign = (v: string | null) => { const n = Number(v); return v === null || !Number.isFinite(n) || n === 0 ? undefined : n > 0 ? "win" : "loss"; };

/**
 * 為替 of the report: per account, each pair × Strategy with the way it runs now and
 * since when, then the positions of the last 30 days, whoever opened them, with who watches for the end and how they closed.
 * From the ledgers (`GET /api/fx/book`), reading only; the positions held now are the FX screen's. Facts only, no verdict.
 */
export function ReportFx() {
  const [books, setBooks] = useState<{ id: string; name: string; book?: FxBook; error?: string }[]>();
  useEffect(() => {
    const stop = new AbortController();
    accountApi.list().then(r => {
      const mine = (Array.isArray(r?.accounts) ? r.accounts : []).filter(isBound).filter(a => a.provider === PROVIDER && a.stage >= 2)
        .map(a => ({ id: a.account_id, name: a.name }));
      if (stop.signal.aborted) return;
      setBooks(mine);
      mine.forEach(a => fxOrdersApi.book(a.id, stop.signal).then(
        book => { if (!stop.signal.aborted) setBooks(all => all?.map(x => x.id === a.id ? { ...x, book } : x)); },
        e => { if (!stop.signal.aborted) setBooks(all => all?.map(x => x.id === a.id ? { ...x, error: messageOf(e) } : x)); }));
    }, () => { if (!stop.signal.aborted) setBooks([]); });
    return () => stop.abort();
  }, []);
  // No FX account that takes orders: the section is left out (the report is the stock one).
  if (!books || books.length === 0) return null;
  return <section className="report-operation report-fx" aria-labelledby="report-fx">
    <h2 id="report-fx">為替</h2>
    {books.map(a => <div key={a.id} className="report-fx-account">
      <h3>{a.name}</h3>
      {a.error && <p role="alert">読めませんでした: {a.error}</p>}
      {!a.book && !a.error && <p role="status">読み込んでいます…</p>}
      {a.book && <FxAccountBook book={a.book} />}
    </div>)}
  </section>;
}

function FxAccountBook({ book }: { book: FxBook }) {
  const held = book.positions.filter(p => p.closed_at === null);
  const closed = book.positions.filter(p => p.closed_at !== null);
  return <>
    <p className="muted report-freshness" role="note">約定の記録: {minuteText(book.fills_noted_at)} に書き留めた分まで・この画面: {minuteText(book.as_of)} に読んだもの。
      今持っている建玉の正しい数は <Link href="/fx">為替</Link> の「注文と建玉」です（ここは書き留めた約定から組み立てています）。</p>
    <h4>ペアと Strategy（いまの形）</h4>
    {book.bindings.length === 0 ? <p>結び付けた Strategy はありません。</p> : <div className="asset-scroll"><table className="strategy-table">
      <thead><tr><th>ペア</th><th>Strategy</th><th>合図</th><th>いまの形</th><th>その形になった時刻</th></tr></thead>
      <tbody>{book.bindings.map(b => <tr key={`${b.pair}-${b.strategy.id}`}>
        <td>{pairText(b.pair)}</td><td>{strategyText(b.strategy)}</td><td>{b.signal ? "出す" : "出さない"}</td>
        <td><span className="report-mode">{MODE_WORDS[b.mode]}</span></td><td>{minuteText(b.since)}</td>
      </tr>)}</tbody>
    </table></div>}
    <p className="muted report-note">全自動は、合図で建てから決済まで自動で送ります。手動は、合図を見て本人が画面で注文します。全自動の間も、画面から手で注文できます（その建玉は「手動」になります）。</p>
    <h4>持っている建玉（書き留めた約定から）</h4>
    <Positions rows={held} open />
    <h4>閉じた建玉（{minuteText(book.from)} から）</h4>
    <Positions rows={closed} />
  </>;
}

/** 持っている建玉は、一部だけ閉じた分を引いた残りの量を出す。 */
export function sizeText(p: FxBookPosition, open?: boolean): string {
  if (p.size === null) return "—";
  const n = open ? Number(p.size) - Number(p.closed_size || 0) : Number(p.size);
  return n.toLocaleString("ja-JP");
}

function Positions({ rows, open }: { rows: FxBookPosition[]; open?: boolean }) {
  if (rows.length === 0) return <p>{open ? "ありません。" : "この期間に閉じた建玉はありません。"}</p>;
  return <div className="asset-scroll"><table className="strategy-table report-fx-positions">
    <thead><tr><th>ペア</th><th>向き</th><th className="num">{open ? "残りの数量" : "数量"}</th><th>建てた時刻</th><th className="num">建値</th>
      {!open && <><th>閉じた時刻</th><th className="num">決済値</th><th className="num">pips</th><th className="num">実現損益（円）</th><th>閉じ方</th></>}
      <th>由来</th><th>出を見る</th></tr></thead>
    <tbody>{rows.map(p => <tr key={p.position}>
      <td>{pairText(p.pair)}</td><td>{sideText(p.side)}</td><td className="num">{sizeText(p, open)}</td>
      <td>{minuteText(p.opened_at)}</td><td className="num">{p.open_price ?? "—"}</td>
      {!open && <><td>{minuteText(p.closed_at)}</td><td className="num">{p.close_price ?? "—"}</td>
        <td className={["num", sign(p.pips)].filter(Boolean).join(" ")}>{signed(p.pips)}</td>
        <td className={["num", sign(p.realized_pnl)].filter(Boolean).join(" ")}>{signed(p.realized_pnl)}</td>
        <td>{p.closed_by ? CLOSE_WORDS[p.closed_by] : "—"}</td></>}
      <td>{originWord(p)}</td><td>{keeperWord(p.keeper)}</td>
    </tr>)}</tbody>
  </table></div>;
}
