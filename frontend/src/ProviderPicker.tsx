import { SHORT_NAME } from "./brand";
import { useEffect, useRef, useState } from "react";
import {
  ApiError, accountApi, jst, providerApi,
  type BoundAccount, type ProviderAccount, type ProviderAccounts, type ProviderItem, type ProviderRead,
} from "./api";
import Modal from "./Modal";
import { Link } from "./nav";
import { readsAccounts } from "./unlocks";
import {
  PROVIDER_POLL_MS, clock, connectionView, envMark, groupDigits, methodLabel, unavailableText,
} from "./providerLabels";
import "./providers.css";

export const messageOf = (error: unknown) => {
  if (!(error instanceof ApiError)) return error instanceof Error ? error.message : String(error);
  // 409 NO_ACCOUNT_CONNECTION (a provider with no account feature at all): the sentence is the Service's own; no gateway to operate.
  if (error.code === "NO_ACCOUNT_CONNECTION") return error.message;
  const how = error.flags?.needs_human ? "ゲートウェイの画面で操作してください" : error.flags?.retryable ? "もう一度読むと、通ることがあります" : "";
  return how ? `${error.message}（${how}）` : error.message;
};

/** "ログイン中の口座" for an account the provider cannot name; otherwise its label, else the last 4 characters. */
export function accountName(a: ProviderAccount): string {
  if (a.identified === false) return "ログイン中の口座（口座番号は取れません）";
  return a.label?.trim() || `…${a.account.slice(-4)}`;
}

type Ask = "accounts" | "read";

function Balance({ read }: { read: ProviderRead }) {
  const b = read.balance;
  const cell = (field: "cash" | "buying_power" | "net_liquidation") => {
    const value = b?.[field];
    return value !== undefined ? groupDigits(value) : unavailableText(b?.unavailable?.[field]);
  };
  return <div className="asset-scroll" role="region" aria-label="残高" tabIndex={0}>
    <table className="strategy-table">
      <thead><tr><th>通貨</th><th>現金</th><th>買付余力</th><th>純資産</th></tr></thead>
      <tbody><tr><th scope="row">{read.currency ?? ""}</th><td>{cell("cash")}</td><td>{cell("buying_power")}</td><td>{cell("net_liquidation")}</td></tr></tbody>
    </table>
  </div>;
}

function Positions({ read }: { read: ProviderRead }) {
  const un = read.positions_unavailable;
  if (un !== undefined) {
    const codes = typeof un === "string" ? [un] : Object.values(un);
    return <p>保有: {unavailableText(codes[0])}</p>;
  }
  if (read.positions.length === 0) return <p>保有 0銘柄（なし）</p>;
  return <>
    <p>保有 {read.positions.length}銘柄</p>
    <div className="asset-scroll" role="region" aria-label="保有" tabIndex={0}>
      <table className="strategy-table">
        <thead><tr><th>銘柄</th><th>数量</th><th>平均コスト</th><th>時価</th></tr></thead>
        <tbody>
          {read.positions.map((p, i) => {
            const name = typeof p.instrument === "string" ? p.instrument : [p.instrument.market, p.instrument.symbol].filter(Boolean).join(" ");
            const value = (v?: string) => v !== undefined ? groupDigits(v) : "このプロバイダーは返しません";
            return <tr key={i}><th scope="row">{name}</th><td>{value(p.quantity)}</td><td>{value(p.avg_price)}</td><td>{value(p.market_value)}</td></tr>;
          })}
        </tbody>
      </table>
    </div>
  </>;
}

/**
 * Makes a QRP account: picks a connected provider's real account and a currency, shows its balance
 * as a sample, then registers it with a name, a stage and the QRP budget. The agreement to read the
 * account afterwards is the one given when the list is read. No order is made.
 */
export default function ProviderPicker({ bound, onBound }: { bound: BoundAccount[]; onBound: () => void }) {
  const [providers, setProviders] = useState<ProviderItem[]>();
  const [loadError, setLoadError] = useState("");
  const [name, setName] = useState("");
  const [accounts, setAccounts] = useState<ProviderAccounts>();
  const [key, setKey] = useState<string>();
  const [currency, setCurrency] = useState("");
  const [result, setResult] = useState<{ provider: string; account: string; currency: string; read: ProviderRead }>();
  const [ask, setAsk] = useState<Ask>();
  const [agreed, setAgreed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [regName, setRegName] = useState("");
  const [regBudget, setRegBudget] = useState("");
  const [done, setDone] = useState("");
  const opener = useRef<HTMLElement | null>(null);

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      if (document.visibilityState !== "hidden") {
        try { const list = await providerApi.list(); if (alive) { setProviders(list.providers); setLoadError(""); } }
        catch (e) { if (alive) setLoadError(messageOf(e)); }
      }
      if (alive) timer = setTimeout(() => void poll(), PROVIDER_POLL_MS);
    }
    void poll();
    return () => { alive = false; clearTimeout(timer); };
  }, []);

  // Only the providers that read accounts are offered (a provider of bars alone, as gmo-coin's crypto, has no account to make one from:
  // 配る版のペルソナ 2026-12-22).
  const views = (providers ?? []).filter(readsAccounts).map(p => ({ p, v: connectionView(p) }));
  const selected = views.find(x => x.p.name === name);
  const usable = selected?.v.up === true;
  const unlisted = accounts !== undefined && !accounts.supported;
  // A provider that lists no accounts is read as the logged-in one (no account number to send).
  const rows: ProviderAccount[] = !accounts ? [] : unlisted ? [{ account: "", identified: false }] : accounts.accounts;
  const account = rows.find(a => a.account === key);
  const currencies = account?.currencies ?? [];
  const chosenCurrency = currencies.length === 1 ? currencies[0] : currency;
  const canRead = usable && (key !== undefined) && /^[A-Z]{3}$/.test(chosenCurrency);
  const taken = (provider: string, acct: string, cur: string) => bound.some(b => b.provider === provider && b.account === acct && b.currency === cur);
  const rowTaken = (a: ProviderAccount) => (a.currencies?.length ?? 0) > 0 && a.currencies!.every(c => taken(name, a.account, c));
  const alreadyBound = account !== undefined && /^[A-Z]{3}$/.test(chosenCurrency) && taken(name, account.account, chosenCurrency);
  const budgetText = regBudget.trim();
  const budgetValid = budgetText === "" || /^\d+(\.\d+)?$/.test(budgetText);
  const defaultName = account ? `${name} ${accountName(account)} ${chosenCurrency}` : "";
  const canBind = usable && account !== undefined && /^[A-Z]{3}$/.test(chosenCurrency) && !alreadyBound && budgetValid && !busy;

  function pick(next: string) {
    setName(next);
    setAccounts(undefined);
    setKey(undefined);
    setCurrency("");
    setResult(undefined);
    setError("");
    setDone("");
  }
  function bind() {
    if (!account) return;
    setBusy(true);
    setError("");
    accountApi.bind({
      name: regName.trim() || defaultName, provider: name, account: account.account, currency: chosenCurrency,
      // Always 1 (読み取り) when made: a stage is raised on the account's own edit only (2026-11-29, the user).
      stage: 1, budget: budgetText === "" ? null : budgetText,
    }).then(r => {
      setDone(`${r.account.name} を登録しました。`);
      setKey(undefined); setCurrency(""); setResult(undefined); setRegName(""); setRegBudget("");
      onBound();
    }, e => setError(messageOf(e))).finally(() => setBusy(false));
  }
  function open(what: Ask) {
    opener.current = document.activeElement as HTMLElement | null;
    setAgreed(false);
    setAsk(what);
  }
  function run(what: Ask) {
    setAsk(undefined);
    setBusy(true);
    setError("");
    if (what === "accounts") {
      providerApi.accounts(name).then(r => { setAccounts(r); setKey(undefined); setResult(undefined); }, e => setError(messageOf(e))).finally(() => setBusy(false));
    } else {
      const id = account?.identified === false ? undefined : key;
      providerApi.read(name, id, chosenCurrency)
        .then(read => setResult({ provider: name, account: account ? accountName(account) : "ログイン中の口座", currency: chosenCurrency, read }), e => setError(messageOf(e)))
        .finally(() => setBusy(false));
    }
  }

  const sentence = ask === "accounts"
    ? `${name} から、口座の一覧を読みます。読むだけで、注文はしません。登録した口座は、画面を開いたときと取り直しのときに、残高と保有をこの確認なしで読みます。`
    : `${account ? accountName(account) : "ログイン中の口座"} の ${chosenCurrency} の残高と保有を読みます。読むだけで、注文はしません。何も保存しません。`;
  const resultProvider = result && views.find(x => x.p.name === result.provider);
  const lost = resultProvider && !resultProvider.v.up
    ? `このプロバイダーは今、${resultProvider.v.text} です。表示は ${result.read.as_of ? jst(result.read.as_of) : "読んだ時"} の値です。` : "";

  return <section className="provider-picker" aria-label={`${SHORT_NAME}の口座を作る`}>
    <h2>{SHORT_NAME}の口座を作る</h2>
    <p className="muted">プロバイダーの実口座を1つ、通貨を1つ選んで、{SHORT_NAME}の口座として登録します。登録するまで何も保存しません。</p>
    {loadError && !providers && <p className="muted">プロバイダーの状態を読めません。{loadError}</p>}
    {providers && views.every(x => !x.v.up) && <p>接続中のプロバイダーがありません。<Link href="/setup#setup-providers">データ設定のプロバイダー</Link></p>}
    {providers && views.length > 0 && <>
      <label className="provider-field">① プロバイダー
        <select aria-label="プロバイダー" value={name} onChange={e => pick(e.target.value)}>
          <option value="">選んでください</option>
          {views.map(({ p, v }) => <option key={p.name} value={p.name} disabled={!v.up}>
            {p.name} ・ {v.up ? `${v.text}${p.connection.last_rx_at ? ` ・ 最終受信 ${clock(p.connection.last_rx_at)}` : ""}` : p.approval !== "APPROVED" ? "未承認" : v.text}
          </option>)}
        </select>
      </label>
      {name && <div className="provider-step">
        <p>② 実口座 <button type="button" className="secondary" disabled={!usable || busy} onClick={() => open("accounts")}>口座を読む</button></p>
        {accounts && unlisted && <p className="muted">このプロバイダーは口座の一覧を返しません。ログインしている口座を読みます。</p>}
        {accounts && rows.length === 0 && <p>口座が返りませんでした。</p>}
        {accounts && <fieldset className="provider-accounts">
          <legend>口座（{jst(accounts.as_of)} に受信）</legend>
          {rows.map(a => <label key={a.account}>
            <input type="radio" name="provider-account" disabled={rowTaken(a)} checked={key === a.account} onChange={() => { setKey(a.account); setCurrency(""); setDone(""); }} />
            {accountName(a)} <span className="provider-env">[{envMark[a.env ?? "UNKNOWN"] ?? "環境 不明"}]</span>
            {a.currencies && a.currencies.length > 0 && <small className="muted"> 通貨 {a.currencies.join("・")}</small>}
            {rowTaken(a) && <small className="muted"> 登録済みです</small>}
          </label>)}
        </fieldset>}
        {account && <>
          {currencies.length > 1
            ? <fieldset className="provider-accounts"><legend>③ 通貨</legend>
              {currencies.map(c => <label key={c}><input type="radio" name="provider-currency" disabled={taken(name, account.account, c)} checked={currency === c} onChange={() => setCurrency(c)} />{c}{c === account.base_currency && <small className="muted"> 基準</small>}{taken(name, account.account, c) && <small className="muted"> 登録済みです</small>}</label>)}
            </fieldset>
            : currencies.length === 1 ? <p>③ 通貨 {currencies[0]}</p>
              : <label className="provider-field">③ 通貨（3文字、例 JPY）<input aria-label="通貨" value={currency} maxLength={3} onChange={e => setCurrency(e.target.value.toUpperCase())} /></label>}
          <p>④ 残高の見本 <button type="button" className="secondary" disabled={!canRead || busy} onClick={() => open("read")}>読む</button></p>
          <form className="account-edit" aria-label="登録する" onSubmit={e => { e.preventDefault(); if (canBind) bind(); }}>
            <p>⑤ 名前・{SHORT_NAME}の予算</p>
            <label className="provider-field">名前 <input aria-label="名前" value={regName} placeholder={defaultName} onChange={e => setRegName(e.target.value)} /></label>
            <label className="provider-field">{SHORT_NAME}の予算（{/^[A-Z]{3}$/.test(chosenCurrency) ? chosenCurrency : "通貨"}、空欄は割り付けなし）
              <input aria-label={`${SHORT_NAME}の予算`} value={regBudget} inputMode="decimal" aria-invalid={!budgetValid} onChange={e => setRegBudget(e.target.value)} /></label>
            <small className="muted">{SHORT_NAME}の予算は、{SHORT_NAME}がこの口座に割り付ける額です。実口座の残高は予算にならず、保存もしません。登録したときの段階は1（読み取り）です。段階は登録後に口座の編集で変えます。登録後に変えられるのは、名前・予算・段階だけです。</small>
            {alreadyBound && <small role="note">この実口座・通貨は登録済みです。</small>}
            <div className="provider-actions"><button type="submit" disabled={!canBind}>登録する</button></div>
          </form>
        </>}
      </div>}
    </>}
    {busy && <p role="status">処理しています…</p>}
    {done && <p role="status">{done}</p>}
    {error && <p role="alert">{error}</p>}
    {result && <div className="provider-result" aria-label="読んだ結果">
      {lost && <p role="status">{lost}</p>}
      <p>{result.account} ・ {result.currency} ・ {result.read.as_of ? jst(result.read.as_of) : "時刻の返答なし"} に受信{result.read.method ? `（${methodLabel[result.read.method] ?? result.read.method}）` : ""}</p>
      <Balance read={{ ...result.read, currency: result.read.currency ?? result.currency }} />
      <Positions read={result.read} />
    </div>}
    {ask && <Modal title="読む前の確認" opener={opener.current} close={() => setAsk(undefined)}>
      <p>{sentence}</p>
      <label><input type="checkbox" checked={agreed} onChange={e => setAgreed(e.target.checked)} />確認しました</label>
      <div className="provider-actions">
        <button type="button" disabled={!agreed} onClick={() => run(ask)}>読む</button>
        <button type="button" className="secondary" onClick={() => setAsk(undefined)}>やめる</button>
      </div>
    </Modal>}
  </section>;
}
