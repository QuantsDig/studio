import { useEffect, useMemo, useRef, useState } from "react";
import { rulesApi, type RuleRow, type RuleScope, type RuleStatus, type Rules as RulesDoc } from "./api";
import { Link } from "./nav";
import { Intro, Sentence } from "./rulesText";
import { NotAdvice } from "./NotAdvice";
import { usePublicDemo } from "./publicDemo";
import "./rules.css";

const STATUSES: RuleStatus[] = ["未対応", "対応中", "対応済み", "受け入れ", "未確認", "現行"];
const SCOPES: RuleScope[] = ["Backtest", "Paper", "Live", "QQL", "データ", "全体"];
const KIND_WORD = { approximation: "近似", convention: "規約" } as const;

type Order = "id" | "date";

let cached: Promise<RulesDoc> | undefined;
/** The ledger of this build, read once for the screen (a failed read is tried again at the next use). */
export function loadRules(): Promise<RulesDoc> {
  cached ??= rulesApi.get().catch(error => { cached = undefined; throw error; });
  return cached;
}
/** For tests: forgets the ledger read before. */
export function forgetRules() { cached = undefined; }

/** The newest `YYYY-MM-DD` written in a row's 測定 (empty when it has none). */
export function measuredOn(row: RuleRow): string {
  return (row.measurement?.match(/\d{4}-\d{2}-\d{2}/g) ?? []).reduce((a, b) => b > a ? b : a, "");
}

const hashId = () => decodeURIComponent(location.hash.replace(/^#/, ""));

function Chip({ on, onClick, children }: { on: boolean; onClick: () => void; children: string }) {
  return <button type="button" className={on ? "rules-chip rules-chip-on" : "rules-chip"} aria-pressed={on} onClick={onClick}>{children}</button>;
}

function Detail({ row }: { row: RuleRow }) {
  return <dl className="rules-detail">
    {row.status_note && <><dt>状態</dt><dd><strong>{row.status}</strong>（<Sentence text={row.status_note} />）</dd></>}
    <dt>対象</dt><dd>{row.scope.join("・")}{row.scope_note && <>（<Sentence text={row.scope_note} />）</>}</dd>
    {row.direction && <><dt>偏りの向き</dt><dd><Sentence text={row.direction} /></dd></>}
    {row.measurement && <><dt>測定</dt><dd><Sentence text={row.measurement} /></dd></>}
    <dt>出典</dt><dd><details className="rules-sources"><summary>文書の名前（手元で確かめるとき・フォークするとき用）</summary><Sentence text={row.sources} docs /></details></dd>
    <dt>このルールを参照している警告</dt>
    <dd>{row.warnings.length === 0 ? "なし" : <ul>{row.warnings.map((w, i) => <li key={i}>
      {w.name ? <code>{w.name}</code> : null}
      {w.planned && <span className="rules-planned">（予定）</span>}
      {w.note && <>{w.name ? "：" : ""}<Sentence text={w.note} /></>}
    </li>)}</ul>}</dd>
  </dl>;
}

function RuleRowView({ row, open, target, toggle }: { row: RuleRow; open: boolean; target: boolean; toggle: () => void }) {
  const ref = useRef<HTMLTableRowElement>(null);
  useEffect(() => { if (target) ref.current?.scrollIntoView?.({ block: "center" }); }, [target]);
  const panel = `rule-${row.id}-detail`;
  return <>
    <tr id={row.id} ref={ref} className={`rules-row${open ? " rules-row-open" : ""}${target ? " rules-row-target" : ""}`}>
      <td data-label="ID" className="rules-id"><button type="button" className="rules-toggle" aria-expanded={open} aria-controls={panel} aria-label={`${row.id} ${row.title}を${open ? "閉じる" : "開く"}`} onClick={toggle}>{row.id}</button></td>
      <td data-label="種別"><span className="rules-kind">{KIND_WORD[row.kind]}</span></td>
      <td data-label="項目" className="rules-title">{row.title}</td>
      <td data-label="エンジンの扱い"><Sentence text={row.engine} /></td>
      <td data-label="現実">{row.reality ? <Sentence text={row.reality} /> : <span className="muted">—</span>}</td>
      <td data-label="状態">{row.status}</td>
    </tr>
    {open && <tr className="rules-detail-row"><td colSpan={6} id={panel}><Detail row={row} /></td></tr>}
  </>;
}

/**
 * The rows to read before the result of a Preview, in this order (2026-11-13): the agreements that the conditions of a
 * result do not show (the costs, the slippage and the tax rate are in them as numbers). Only the choice is made here: every word shown
 * is the ledger's own, with its 状態 as written.
 */
export const READ_FIRST = ["R1", "K1", "K10", "R19", "K8"];

function ReadFirstItem({ row }: { row: RuleRow }) {
  const [open, setOpen] = useState(false);
  const panel = `read-first-${row.id}`;
  return <li>
    <button type="button" className="rules-read-first-toggle" aria-expanded={open} aria-controls={panel} onClick={() => setOpen(o => !o)}>
      <span className="rules-id">{row.id}</span> {row.title}<small className="muted">（{row.status}）</small>
    </button>
    {open && <div id={panel} className="rules-read-first-body">
      <p><strong>エンジンの扱い</strong>: <Sentence text={row.engine} /></p>
      {row.reality && <p><strong>現実</strong>: <Sentence text={row.reality} /></p>}
      {row.status_note && <p><strong>状態</strong>: <Sentence text={row.status_note} /></p>}
      <p><a href={`#${row.id}`}>{row.id}の行を一覧で開く</a></p>
    </div>}
  </li>;
}

/** 「試算の結果を読む前に」: a few rows of the ledger, as a way in; the whole ledger is below. */
function ReadFirst({ rows }: { rows: RuleRow[] }) {
  const picked = READ_FIRST.map(id => rows.find(r => r.id === id)).filter((r): r is RuleRow => r !== undefined);
  if (picked.length === 0) return null;
  return <section className="rules-read-first" aria-labelledby="rules-read-first-heading">
    <h2 id="rules-read-first-heading">試算の結果を読む前に（{picked.length}点）</h2>
    <p className="muted">結果の条件欄に数値で出ない取り決めの中から選んだ{picked.length}行です。押すと、台帳に書いてある内容が開きます。全体は下の一覧（{rows.length}件）です。</p>
    <ol>{picked.map(r => <ReadFirstItem key={r.id} row={r} />)}</ol>
  </section>;
}

/** 「前提とルール」: the ledger of known approximations (K) and conventions (R), read from the Service. */
export default function Rules() {
  const [doc, setDoc] = useState<RulesDoc>();
  const [error, setError] = useState("");
  const [kind, setKind] = useState<RuleRow["kind"] | "">("");
  const [status, setStatus] = useState<RuleStatus | "">("");
  const [scope, setScope] = useState<RuleScope | "">("");
  const [order, setOrder] = useState<Order>("id");
  const [opened, setOpened] = useState<string[]>([]);
  const [target, setTarget] = useState(hashId());
  useEffect(() => {
    let live = true;
    loadRules().then(d => { if (live) setDoc(d); }, e => { if (live) setError(e instanceof Error ? e.message : String(e)); });
    return () => { live = false; };
  }, []);
  // `/rules#K1` opens the row and shows it (a link shared as it is opens the same row).
  useEffect(() => {
    const onHash = () => setTarget(hashId());
    addEventListener("popstate", onHash);
    addEventListener("hashchange", onHash);
    return () => { removeEventListener("popstate", onHash); removeEventListener("hashchange", onHash); };
  }, []);
  const targetRow = doc?.rows.find(r => r.id === target);
  useEffect(() => {
    if (!targetRow) return;
    setKind(""); setStatus(""); setScope("");
    setOpened(before => before.includes(targetRow.id) ? before : [...before, targetRow.id]);
  }, [targetRow]);

  const rows = doc?.rows ?? [];
  // The public demo tries the made-up pair alone: the ledger is the whole app's (検証 2026-12-22: stocks, delisting, tax and Live
  // rules where the demo has none of them). Said above it, and its 5 rows to read first (all of stocks) are left out.
  const publicDemo = usePublicDemo();
  const count = (pick: (r: RuleRow) => boolean) => rows.filter(pick).length;
  const shown = useMemo(() => {
    const kept = rows.filter(r => (!kind || r.kind === kind) && (!status || r.status === status) && (!scope || r.scope.includes(scope)));
    // Newest measurement first; rows without a measured day keep the id order after them.
    return order === "date" ? kept.map((r, i) => ({ r, i })).sort((a, b) => measuredOn(b.r).localeCompare(measuredOn(a.r)) || a.i - b.i).map(x => x.r) : kept;
  }, [rows, kind, status, scope, order]);

  if (error) return <section className="state" role="alert"><h1>前提とルール</h1><p>{error}</p></section>;
  if (!doc) return <section className="state"><h1>前提とルール</h1><p role="status">読み込んでいます…</p></section>;
  // The first paragraph of the document stays in view; what the words mean is one fold below it.
  const [lead, ...others] = doc.intro.split(/\n\s*\n/);
  const rest = forReaders(others.join("\n\n"));
  const toggle = (id: string) => setOpened(before => before.includes(id) ? before.filter(x => x !== id) : [...before, id]);
  return <div className="rules-page">
    <h1>前提とルール</h1>
    <div className="rules-intro">
      <Intro text={lead} />
      {rest && <details><summary>読み方（種別・ID・状態・ラベル・出典・測定）</summary><Intro text={rest} /></details>}
    </div>
    {publicDemo
      ? <p className="rules-demo-note" role="note">公開デモで試せるのは、架空のペア DIG/JPY の足と、為替の Strategy の試算だけです。この一覧はアプリ全体の取り決めなので、日本株・上場廃止・税・運用（Live）など、デモに無いものの行も並んでいます。</p>
      : <ReadFirst rows={rows} />}
    <NotAdvice className="muted rules-not-advice" />
    <div className="rules-filters" role="group" aria-label="絞り込み">
      <div role="group" aria-label="種別">
        <Chip on={kind === ""} onClick={() => setKind("")}>{`すべて ${rows.length}`}</Chip>
        <Chip on={kind === "convention"} onClick={() => setKind("convention")}>{`規約 ${count(r => r.kind === "convention")}`}</Chip>
        <Chip on={kind === "approximation"} onClick={() => setKind("approximation")}>{`近似 ${count(r => r.kind === "approximation")}`}</Chip>
      </div>
      <div role="group" aria-label="状態"><span className="rules-filter-label">状態</span>
        {STATUSES.map(s => <Chip key={s} on={status === s} onClick={() => setStatus(status === s ? "" : s)}>{`${s} ${count(r => r.status === s)}`}</Chip>)}
      </div>
      <div role="group" aria-label="対象"><span className="rules-filter-label">対象</span>
        {SCOPES.map(s => <Chip key={s} on={scope === s} onClick={() => setScope(scope === s ? "" : s)}>{`${s} ${count(r => r.scope.includes(s))}`}</Chip>)}
      </div>
      <div role="group" aria-label="並び"><span className="rules-filter-label">並び</span>
        <Chip on={order === "id"} onClick={() => setOrder("id")}>IDの順</Chip>
        <Chip on={order === "date"} onClick={() => setOrder("date")}>測った日が新しい順</Chip>
      </div>
    </div>
    <p className="muted rules-count" role="status">{shown.length === rows.length ? `${rows.length}件` : `${shown.length}件を表示（全${rows.length}件）`}</p>
    {shown.length === 0 ? <p>この条件に当たる行はありません。</p> : <table className="rules-table">
      <thead><tr><th scope="col">ID</th><th scope="col">種別</th><th scope="col">項目</th><th scope="col">エンジンの扱い</th><th scope="col">現実</th><th scope="col">状態</th></tr></thead>
      <tbody>{shown.map(r => <RuleRowView key={r.id} row={r} open={opened.includes(r.id)} target={r.id === target} toggle={() => toggle(r.id)} />)}</tbody>
    </table>}
  </div>;
}

/** The words that name the page, for a link from another screen. */
export const RULES_PATH = "/rules";

/**
 * 「（前提とルール K3・R13）」 after a warning: the rows whose `参照する警告` names it. Shows nothing
 * while the ledger is unread, for a name no row has, and for a planned name (the screens do not
 * have it yet). The words of the warning are not changed.
 */
export function RuleLink({ warning }: { warning: string }) {
  const [doc, setDoc] = useState<RulesDoc>();
  useEffect(() => {
    let live = true;
    loadRules().then(d => { if (live) setDoc(d); }, () => {});
    return () => { live = false; };
  }, []);
  const ids = doc?.rows.filter(r => r.warnings.some(w => w.name === warning && !w.planned)).map(r => r.id) ?? [];
  if (ids.length === 0) return null;
  return <small className="rules-link">（前提とルール {ids.map((id, i) => <span key={id}>{i > 0 && "・"}<Link href={`${RULES_PATH}#${id}`}>{id}</Link></span>)}）</small>;
}

/**
 * The document's opening, less what is for those who write it (how the rows are kept up, how the Service reads them):
 * the person reading the rules gets what the words mean, not the names of the developers' files.
 */
export function forReaders(text: string): string {
  return text.split(/\n\s*\n/)
    .filter(p => !p.startsWith("読み取りの書式"))
    .map(p => p.split("\n").filter(line => !/^- \*\*(この文書の位置づけ|追記の規則)\*\*/.test(line)).join("\n"))
    .filter(p => p.trim() !== "")
    .join("\n\n");
}
