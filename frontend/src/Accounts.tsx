import { SHORT_NAME } from "./brand";
import { Term } from "./Term";
import { useEffect, useState } from "react";
import ProviderPicker, { accountName, messageOf } from "./ProviderPicker";
import {
  accountApi, isBound, jst, operationApi,
  type AccountCheck, type AccountStage, type BoundAccount, type DirectAccount, type OperationRow, type ProviderRead,
} from "./api";
import { Link } from "./nav";
import { envMark, groupDigits, methodLabel, subtractDecimal, unavailableText } from "./providerLabels";
import "./providers.css";

const yen = (s: string) => `${Number(s).toLocaleString("ja-JP")}円`;
/** The stages (live.md §3): 2–4 send orders. 3 and 4 only on an account its provider says is PAPER; 2 also on a REAL one (the manual currency orders, §4). */
export const STAGE_TEXT: Record<AccountStage, string> = {
  0: "段階0（コードのみ・実口座は読みません）",
  1: "段階1（読み取り）",
  2: "段階2（1件ずつ手で承認して発注）",
  3: "段階3（毎日の注文案を確認して発注）",
  4: "段階4（毎日の注文案を確認なしで発注）",
};
const stageText = (stage: number) => STAGE_TEXT[stage as AccountStage] ?? `段階${stage}`;

/** The name of the real account a QRP account is bound to, as the provider gave it. */
export const boundName = (a: BoundAccount) => accountName({ account: a.account, label: a.label, identified: a.account !== "" });

function Check({ account }: { account: DirectAccount }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<AccountCheck>();
  const [error, setError] = useState("");
  return <div>
    <button type="button" className="secondary" disabled={busy} onClick={() => {
      if (!window.confirm(`${account.name} の実口座に接続して、買付余力と保有を読みます。よろしいですか。`)) return;
      setBusy(true); setError(""); setResult(undefined);
      accountApi.check(account.account_id).then(setResult, e => setError(messageOf(e))).finally(() => setBusy(false));
    }}>接続を確かめる（読み取りのみ）</button>
    {error && <p role="alert">{error}</p>}
    {result && <p role="status">買付余力 {yen(result.buying_power)}、保有 {result.holdings.length} 銘柄
      {result.holdings.length > 0 && `（${result.holdings.map(h => `${h.instrument} ${h.shares}株`).join("、")}）`}</p>}
  </div>;
}

/** The real account's figures, as the provider gave them; a field it left out says why, a failure says what happened. */
function RealNumbers({ account, read, error, busy }: { account: BoundAccount; read?: ProviderRead; error: string; busy: boolean }) {
  if (account.stage < 1) return <p className="muted">段階0のため、実口座は読みません。</p>;
  const b = read?.balance;
  const cell = (field: "cash" | "buying_power") => b?.[field] !== undefined ? `${groupDigits(b[field]!)} ${account.currency}` : unavailableText(b?.unavailable?.[field]);
  return <>
    {busy && !read && <p role="status">読んでいます…</p>}
    {error && <p role="alert">読めませんでした: {error}{read?.as_of ? `。最後に受信 ${jst(read.as_of)}` : ""}</p>}
    {read && <>
      <p>現金 {cell("cash")}　買付余力 {cell("buying_power")}</p>
      <small className="muted">{read.as_of ? jst(read.as_of) : "時刻の返答なし"} に受信{read.method ? `（${methodLabel[read.method] ?? read.method}）` : ""}。保存していません。</small>
    </>}
  </>;
}

/** Real minus QRP: the buying power if the provider gives it, else the cash; the basis is always said. */
function Difference({ account, read }: { account: BoundAccount; read?: ProviderRead }) {
  if (account.budget === undefined) return <p className="muted">差: {SHORT_NAME}の予算を割り付けると出ます。</p>;
  const b = read?.balance;
  const basis = b?.buying_power !== undefined ? { label: "買付余力", value: b.buying_power } : b?.cash !== undefined ? { label: "現金", value: b.cash } : undefined;
  if (!basis) return <p className="muted">差: 実口座の数を読めていません。</p>;
  const diff = subtractDecimal(basis.value, account.budget);
  if (diff === undefined) return <p className="muted">差: 数を比べられません。</p>;
  const sign = diff.startsWith("-") || diff === "0" ? "" : "+";
  return <p>{`差（実口座の${basis.label} − ${SHORT_NAME}の予算）　${sign}${groupDigits(diff)} ${account.currency}`}</p>;
}

function Edit({ account, done, cancel }: { account: BoundAccount; done: () => void; cancel: () => void }) {
  const [name, setName] = useState(account.name);
  const [budget, setBudget] = useState(account.budget ?? "");
  const [stage, setStage] = useState<AccountStage>(account.stage);
  // Ordering stages as the Service takes them: up to 4 on a paper account, 2 on a real one (an order pressed for each time), else 1.
  const stages: AccountStage[] = account.env === "PAPER" ? [1, 0, 2, 3, 4] : account.env === "REAL" ? [1, 0, 2] : [1, 0];
  const [hedging, setHedging] = useState(account.hedging ?? false);
  const [ai, setAi] = useState(account.ai_trading ?? false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const trimmed = budget.trim();
  const valid = name.trim() !== "" && (trimmed === "" || /^\d+(\.\d+)?$/.test(trimmed));
  return <form className="account-edit" onSubmit={e => {
    e.preventDefault();
    setBusy(true); setError("");
    accountApi.update(account.account_id, { name: name.trim(), stage, budget: trimmed === "" ? null : trimmed, ...(hedging !== (account.hedging ?? false) ? { hedging } : {}), ...(ai !== (account.ai_trading ?? false) ? { ai_trading: ai } : {}) })
      .then(done, err => setError(messageOf(err))).finally(() => setBusy(false));
  }}>
    <label className="provider-field">名前 <input value={name} onChange={e => setName(e.target.value)} required /></label>
    <label className="provider-field">{SHORT_NAME}の予算（{account.currency}、空欄は割り付けなし）
      <input value={budget} inputMode="decimal" onChange={e => setBudget(e.target.value)} aria-invalid={!valid} /></label>
    <label className="provider-field">段階<Term name="発注の段階" />
      <select aria-label="段階" value={stage} onChange={e => setStage(Number(e.target.value) as AccountStage)}>
        {stages.map(n => <option key={n} value={n}>{STAGE_TEXT[n].replace(/^段階(\d)（(.*)）$/, "$1 $2")}</option>)}
      </select></label>
    {account.env === "PAPER" ? <small className="muted">段階2〜4はペーパーの口座だけで選べます。口座に結び付けた運用を作るには段階3以上にします。段階4では、夜の注文案を朝に確認なしで送ります。</small>
      : account.env === "REAL" ? <small className="muted">実際のお金の口座は段階2までです。段階2で出せるのは、為替のチャートの「買い」「売り」で毎回押す注文と、為替のチャートで「自動」の印を付けた結び付けの合図の注文です（運用の注文は出しません）。</small>
      : <small className="muted">発注の段階（2〜4）は、プロバイダーがペーパーか実際のお金の口座と言った口座だけで選べます。</small>}
    {account.provider === "gmo-fx" && <label className="provider-field"><input type="checkbox" checked={hedging} onChange={e => setHedging(e.target.checked)} /> 両建てをする（同じペアの買いと売りを同時に持つ）
      <small className="muted">外すと、反対の向きの建玉があるときの「買い」「売り」は決済になります。為替の手動の注文だけが使う設定です。</small></label>}
    {/* 旧Issue 1475: which account an AI in the browser may send currency orders for. */}
    {account.provider === "gmo-fx" && <label className="provider-field"><input type="checkbox" checked={ai} onChange={e => setAi(e.target.checked)} /> ブラウザの AI の売買を許す
      <small className="muted">入れると、為替のチャートを開いている間、ブラウザの AI（WebMCP）がこの口座へ為替の注文（新規・決済・取り消し）を送れます。検査と手順は「買い」「売り」を押した時と同じで、今日の注文に「ブラウザの AI（名前）」と残ります。自動の印・口座・予算は AI から変えられません。この設定は、自宅LANの端末からは変えられません。段階2以上の口座で使えます。</small></label>}
    <small className="muted">紐づけ先（プロバイダー・実口座・通貨）は変えられません。変えたいときは新しい口座を作ります。</small>
    {error && <p role="alert">{error}</p>}
    <div className="provider-actions">
      <button type="submit" disabled={busy || !valid}>保存する</button>
      <button type="button" className="secondary" onClick={cancel}>やめる</button>
    </div>
  </form>;
}

/** One QRP account: what it is bound to, the budget QRP allots (never read from the real account), and the real figures apart. */
/** The operations bound to an account and what each is allotted, against the account's QRP budget (live.md §3: their sum stays within it). */
function BoundOperations({ account, operations }: { account: BoundAccount; operations?: OperationRow[] }) {
  const mine = (operations ?? []).filter(o => o.account.kind === "bound" && o.account.account_id === account.account_id && o.stopped_at === null);
  if (!operations) return null;
  if (mine.length === 0) return account.stage >= 3 ? <p className="muted">この口座に結び付けた運用はまだありません。Strategyの「運用を始める」で、この口座を選んで作ります。</p> : null;
  const sum = mine.reduce((n, o) => n + Number(o.account.initial_cash ?? 0), 0);
  return <div className="account-bound-operations">
    <p>結び付けた運用（{mine.length}本）: 割り付けの合計 {groupDigits(String(sum))} {account.currency}</p>
    <ul className="account-operations">
      {mine.map(o => <li key={o.operation_id}><Link href={`/operations/${o.operation_id}`}>{o.name ?? o.operation_id}</Link>　割り付け {o.account.initial_cash ? `${groupDigits(o.account.initial_cash)} ${account.currency}` : "—"}</li>)}
    </ul>
  </div>;
}

function BoundCard({ account, changed, operations }: { account: BoundAccount; changed: () => void; operations?: OperationRow[] }) {
  const [read, setRead] = useState<ProviderRead>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState(false);
  const load = () => {
    if (account.stage < 1) return;
    setBusy(true); setError("");
    accountApi.real(account.account_id).then(setRead, e => setError(messageOf(e))).finally(() => setBusy(false));
  };
  useEffect(load, [account.account_id, account.stage]); // eslint-disable-line react-hooks/exhaustive-deps
  return <article className="account-card" aria-label={account.name}>
    <h3>{account.name}</h3>
    <p className="muted">紐づけ先: {account.provider}・{boundName(account)}
      {account.env && <> <span className="provider-env">[{envMark[account.env] ?? "環境 不明"}]</span></>}・通貨 {account.currency}・{stageText(account.stage)}{account.ai_trading ? "・ブラウザの AI の売買を許す" : ""}</p>
    <dl className="account-rows">
      <dt>{SHORT_NAME}の予算</dt>
      <dd>{account.budget !== undefined ? `${groupDigits(account.budget)} ${account.currency}` : "割り付けなし"}
        <small className="muted">　{SHORT_NAME}が割り付けた額。実口座を読んだ数ではありません。</small></dd>
      <dt>実口座の実数</dt>
      <dd><RealNumbers account={account} read={read} error={error} busy={busy} /></dd>
    </dl>
    {account.stage >= 1 && <Difference account={account} read={read} />}
    <BoundOperations account={account} operations={operations} />
    {editing
      ? <Edit account={account} done={() => { setEditing(false); changed(); }} cancel={() => setEditing(false)} />
      : <div className="provider-actions">
        {account.stage >= 1 && <button type="button" className="secondary" disabled={busy} onClick={load}>読み取り直す</button>}
        <button type="button" className="secondary" onClick={() => setEditing(true)}>名前・予算・段階を変える</button>
      </div>}
  </article>;
}

/** Virtual accounts are the operations' own: shown here so that every account is in one list. */
function VirtualAccounts({ operations }: { operations?: OperationRow[] }) {
  const rows = (operations ?? []).filter(o => o.account.kind === "virtual" && o.stopped_at === null);
  if (rows.length === 0) return null;
  return <section aria-label="仮想口座">
    <h2>仮想口座</h2>
    <p className="muted">運用ごとに1つ、運用を作ると一緒にできます。残高は運用の台帳の現金です。</p>
    <ul className="account-operations">
      {rows.map(o => <li key={o.operation_id}><Link href={`/operations/${o.operation_id}`}>{o.name ?? o.operation_id}</Link>
        　{o.book ? `台帳の現金 ${yen(o.book.cash)}` : "台帳はまだありません"}</li>)}
    </ul>
  </section>;
}

/** The Live accounts: the QRP accounts bound to a provider's real account, the budget allotted to each, and the way to make one (live.md). */
export default function Accounts() {
  const [accounts, setAccounts] = useState<(BoundAccount | DirectAccount)[]>();
  const [error, setError] = useState("");
  const load = () => accountApi.list().then(r => setAccounts(r.accounts), e => setError(messageOf(e)));
  const [operations, setOperations] = useState<OperationRow[]>();
  useEffect(() => { void load(); operationApi.list().then(r => setOperations(r.operations), () => setOperations([])); }, []);
  const bound = (accounts ?? []).filter(isBound);
  const direct = (accounts ?? []).filter((a): a is DirectAccount => !isBound(a));
  return <section>
    <h1>口座（Live）</h1>
    <p>{SHORT_NAME}の口座は、プロバイダーの実口座を1つ・通貨を1つ紐づけ、{SHORT_NAME}の予算を割り付けたものです。認証情報は保存しません。</p>
    {error && <p role="alert">{error}</p>}
    {accounts?.length === 0 && <p>{SHORT_NAME}の口座はまだありません。</p>}
    {bound.map(a => <BoundCard key={`${a.account_id}/${a.version}`} account={a} changed={() => void load()} operations={operations} />)}
    <VirtualAccounts operations={operations} />
    <ProviderPicker bound={bound} onBound={() => void load()} />
    {direct.length > 0 && <section aria-label="旧形式の口座">
      <h2>旧形式の口座（証券会社のアプリに直接つなぐ）</h2>
      <p className="muted">プロバイダーができる前に登録した口座です。読み取りだけ使えます。</p>
      {direct.map(a => <article key={a.account_id}>
        <h3>{a.name}</h3>
        <p>{a.account_type === "JP_TOKUTEI" ? "特定口座" : "一般口座"}・{a.host}:{a.port}</p>
        <Check account={a} />
      </article>)}
    </section>}
  </section>;
}
