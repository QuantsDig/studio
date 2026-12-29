import { SHORT_NAME } from "./brand";
import { useEffect, useRef, useState, type FormEvent } from "react";
import {
  ApiError, ProviderParamError, providerApi,
  type HistoryBatch, type HistoryDataset, type HistoryPlan, type ProviderItem, type ProviderCheck, type ProviderDoctor, type ProviderList, type ProviderParam, type ProviderPlan,
} from "./api";
import {
  PROVIDER_POLL_MS, approvalLabel, carriedText, clock, clockTitle, connectionOn, connectionView, doctorLabel, lacking, shortFingerprint, sizeText, valuesSummary,
} from "./providerLabels";
import "./providers.css";
import { Link } from "./nav";

const messageOf = (error: unknown) => error instanceof Error ? error.message : String(error);

/** What the "プロバイダー" section on /setup says in one line. */
export function providerCounts(providers: ProviderItem[]) {
  const approved = providers.filter(p => p.approval === "APPROVED").length;
  const views = providers.map(connectionView);
  return {
    total: providers.length,
    approved,
    unapproved: providers.length - approved,
    up: views.filter(v => v.up).length,
    attention: providers.filter((p, i) => p.approval === "APPROVED" && views[i].attention).length,
    /** Each provider with something still lacking, and the first such thing: the next step, in one line. */
    next: providers.map(p => ({ name: p.name, line: lacking(p) })).filter((n): n is { name: string; line: string } => n.line !== undefined),
  };
}

/** The place the provider is started from or connected to, in the words of the person who must approve it. */
function Launch({ provider, intro, aria }: { provider: ProviderItem; intro: string; aria: string }) {
  const launch = provider.launch;
  if (launch.mode === "spawn") {
    return <>
      <p>{intro}</p>
      {launch.command?.length
        ? <pre className="provider-pre" aria-label={aria} tabIndex={0}>{launch.command.join(" ")}</pre>
        : <p className="muted">この機械で使う起動コマンドが宣言されていません。</p>}
    </>;
  }
  const e = launch.endpoint;
  const where = e.kind === "uds" ? `同じPCの ${e.path ?? ""}` : `${e.host ?? ""}:${e.port ?? ""}${e.cert_fingerprint ? `\n証明書の指紋 ${shortFingerprint(e.cert_fingerprint)}` : ""}`;
  return <>
    <p>{intro}</p>
    <pre className="provider-pre" aria-label={aria} tabIndex={0}>{where}</pre>
  </>;
}

/**
 * What the approval allows besides the connection: what is fetched and where it is put, and the command that starts the provider when it
 * is absent (provider.md §10.1). Facts only; the approval is the permission for the download.
 */
function Plan({ plan, name }: { plan: ProviderPlan; name: string }) {
  const home = `providers/${name}`;
  return <div className="provider-plan" role="group" aria-label="準備と起動（承認が許すこと）">
    <h4>準備と起動</h4>
    {plan.install.length > 0 && <ol>
      {plan.install.map((step, i) => <li key={i}>
        {step.kind === "files" && <>ファイルを置く: <code>{step.from}</code> → <code>{home}/app/{step.to}</code></>}
        {step.kind === "venv" && <>
          専用の環境（Python {step.python}）を <code>{home}/venv/</code> に作り、<code>{step.index}</code> から次の物を取得する
          <div className="asset-scroll" role="region" aria-label="取得する物" tabIndex={0}>
            <table className="strategy-table">
              <thead><tr><th>名前</th><th>版</th><th>sha256</th><th>大きさ</th></tr></thead>
              <tbody>{step.packages.map(p => <tr key={p.name}>
                <td>{p.name}{p.source && <small>ソースからビルド</small>}</td><td>{p.version}</td>
                <td title={p.sha256.join("\n")}>{p.sha256.map(shortFingerprint).join("・")}</td>
                <td>{sizeText(p.size_bytes)}</td>
              </tr>)}</tbody>
            </table>
          </div>
          {step.packages.some(p => p.source) && <p role="note">「ソースからビルド」の物は、配布元のビルド手順（setup.py）がこのPCで走ります（中身はsha256で固定）。</p>}
        </>}
        {step.kind === "check" && <>読み取りの適合検査を流す（書き込みは流しません）</>}
      </li>)}
    </ol>}
    {plan.auto_start && <>
      <p>常駐していないときは、{SHORT_NAME}が次のコマンドで起動します{plan.auto_start.wait_s ? `（ソケットができるまで ${plan.auto_start.wait_s} 秒待ちます）` : ""}。</p>
      {plan.auto_start.command?.length
        ? <pre className="provider-pre" aria-label="起動コマンド（準備と起動）" tabIndex={0}>{plan.auto_start.command.join(" ")}</pre>
        : <p className="muted">この機械で使う起動コマンドが宣言されていません。</p>}
    </>}
  </div>;
}

/**
 * What is still lacking, in one line, and the buttons that do the rest: prepare, start, stop, and a look at each item. The person's own
 * part is the approval and the login in the broker's app; the press of a button is the human confirmation the Service asks for.
 */
function Operate({ provider, changed }: { provider: ProviderItem; changed: (p: ProviderItem) => void }) {
  const [busy, setBusy] = useState<"" | "install" | "start" | "stop" | "doctor">("");
  const [failure, setFailure] = useState("");
  const [doctor, setDoctor] = useState<ProviderDoctor>();
  const approved = provider.approval === "APPROVED";
  const line = lacking(provider);
  const state = provider.connection.state;
  const preparable = approved && !!provider.plan?.install.length && provider.prepared !== true;
  const startable = approved && (provider.missing_params ?? []).length === 0 && provider.prepared !== false && !connectionOn(state);
  async function act(kind: "install" | "start" | "stop") {
    setBusy(kind);
    setFailure("");
    try {
      changed(await providerApi[kind](provider.name));
    } catch (error) {
      setFailure(messageOf(error));
    } finally {
      setBusy("");
    }
  }
  async function look() {
    setBusy("doctor");
    setFailure("");
    try {
      setDoctor(await providerApi.doctor(provider.name));
    } catch (error) {
      setFailure(messageOf(error));
    } finally {
      setBusy("");
    }
  }
  return <div className="provider-operate">
    <p className="provider-lacking">{line ? `あと足りないもの: ${line}` : "足りないものはありません。"}</p>
    <div className="provider-actions">
      {preparable && <button type="button" disabled={busy !== ""} onClick={() => void act("install")}>{provider.install ? "準備をやり直す" : "準備する"}</button>}
      {startable && <button type="button" disabled={busy !== ""} onClick={() => void act("start")}>始める</button>}
      {approved && connectionOn(state) && <button type="button" className="secondary" disabled={busy !== ""} onClick={() => void act("stop")}>接続を止める</button>}
      <button type="button" className="secondary" disabled={busy !== ""} onClick={() => void look()}>状態を調べる</button>
    </div>
    {busy === "install" && <p role="status">準備しています…（取得に時間がかかることがあります）</p>}
    {failure && <p role="alert">{failure}</p>}
    {doctor && <div className="provider-doctor">
      <p className="muted"><small><span title={clockTitle(doctor.at)}>{clock(doctor.at)}</span> に調べました。見つけた事実を1項目ずつ並べています。</small></p>
      <ul aria-label="調べた結果">{doctor.items.map((d, i) => <li key={i}><strong>{doctorLabel[d.result]}</strong> {d.item}: {d.fact}</li>)}</ul>
    </div>}
  </div>;
}

function Fingerprint({ value }: { value: string }) {
  return <details className="provider-fingerprint">
    <summary>指紋 sha256: {shortFingerprint(value)}</summary>
    <code>{value}</code>
  </details>;
}

function CheckLine({ check, provider }: { check: ProviderCheck; provider: ProviderItem }) {
  const failed = check.steps.find(s => !s.ok);
  const spawn = provider.launch.mode === "spawn";
  const step = (name: string) => check.steps.find(s => s.name === name);
  let parts: string[];
  if (failed) {
    const what = failed.name === "open"
      ? (spawn ? "起動できませんでした" : "つながりませんでした")
      : failed.name === "ping" ? "応答がありませんでした" : "spec を取得できませんでした";
    parts = [`${what}${failed.detail ? `: ${failed.detail}` : ""}`];
  } else {
    parts = [];
    const open = step("open");
    if (open && spawn) parts.push(`起動 ${open.ms}ミリ秒`);
    const ping = step("ping");
    if (ping) parts.push(`応答 ${ping.ms}ミリ秒`);
    parts.push(provider.connection.protocol ? `hello 成功（規格 ${provider.connection.protocol}）` : "hello 成功");
    if (step("spec")) parts.push("spec を取得");
  }
  return <div className="provider-check">
    <p><span title={clockTitle(check.at)}>{clock(check.at)}</span> に確認 ・ {parts.join(" ・ ")}</p>
    {!!check.stderr_head?.length && <details><summary>プロバイダーが書いたもの</summary><pre className="provider-pre" tabIndex={0}>{check.stderr_head.join("\n")}</pre></details>}
  </div>;
}

function Field({ param, value, set, error }: { param: ProviderParam; value: string; set: (value: string) => void; error?: string }) {
  const hint = param.default ? `既定 ${param.default}` : param.required ? "必須" : undefined;
  return <div className="provider-field">
    <label>
    <span>{param.label}</span>
    {param.kind === "choice"
      ? <select value={value} onChange={e => set(e.target.value)}>
        <option value="">{param.default ? `既定（${param.default}）` : "選んでください"}</option>
        {(param.choices ?? []).map(c => <option key={c} value={c}>{c}</option>)}
      </select>
      : <input value={value} placeholder={hint} inputMode={param.kind === "port" || param.kind === "int" ? "numeric" : "text"} onChange={e => set(e.target.value)} />}
    </label>
    {error && <small role="alert">{error}</small>}
  </div>;
}

/**
 * A secret (an API key and the like): typed hidden, never filled in from the Service, which only says whether one is set. Left empty, the
 * stored value stays; 「消す」 marks it for deletion on save (not offered when the provider needs it).
 */
function SecretField({ param, set: isSet, value, setValue, erase, setErase, error }: {
  param: ProviderParam; set: boolean; value: string; setValue: (value: string) => void; erase: boolean; setErase: (erase: boolean) => void; error?: string;
}) {
  const state = erase ? "保存すると消します" : isSet ? "入っています" : "入っていません";
  return <div className="provider-field provider-secret">
    <label>
    <span>{param.label} <small className="muted">{state}</small></span>
    <input type="password" value={value} autoComplete="new-password" spellCheck={false} disabled={erase}
      placeholder={isSet ? "入れ直すときだけ書く" : param.required ? "必須" : param.optional ? "任意" : undefined}
      onChange={e => setValue(e.target.value)} />
    </label>
    {isSet && !param.required && (erase
      ? <button type="button" className="link" onClick={() => setErase(false)}>消すのをやめる</button>
      : <button type="button" className="link" onClick={() => { setValue(""); setErase(true); }}>消す</button>)}
    {error && <small role="alert">{error}</small>}
  </div>;
}

/**
 * The connection target (params the provider declares) and the connection check. A secret's value is never read back: its draft starts
 * empty, and on save it is left out (kept), sent as typed (replaced) or sent as `null` (deleted) — provider.md §10.1.
 */
function Target({ provider, changed }: { provider: ProviderItem; changed: (p: ProviderItem) => void }) {
  const secret = (p: ProviderParam) => p.kind === "secret";
  const initial = () => Object.fromEntries(provider.params.map(p => [p.name, secret(p) ? "" : provider.values[p.name] ?? ""]));
  const [draft, setDraft] = useState<Record<string, string>>(initial);
  const [erase, setErase] = useState<Record<string, boolean>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [status, setStatus] = useState("");
  const [failure, setFailure] = useState("");
  const [busy, setBusy] = useState<"" | "save" | "check">("");
  const dirty = provider.params.some(p => secret(p)
    ? (draft[p.name] ?? "").trim() !== "" || !!erase[p.name]
    : (draft[p.name] ?? "").trim() !== (provider.values[p.name] ?? ""));
  const hasSecret = provider.params.some(secret);
  // Every field is a key the provider runs without: the approval is enough to use what needs none.
  const optionalOnly = provider.params.length > 0 && provider.params.every(p => secret(p) && p.optional === true);

  async function save(): Promise<ProviderItem | undefined> {
    setErrors({});
    setFailure("");
    const values: Record<string, string | null> = {};
    for (const p of provider.params) {
      const v = (draft[p.name] ?? "").trim();
      if (secret(p) && erase[p.name]) values[p.name] = null;
      else if (v !== "") values[p.name] = v;
    }
    try {
      const next = await providerApi.saveSettings(provider.name, values);
      changed(next);
      setDraft(d => Object.fromEntries(Object.entries(d).map(([k, v]) => [k, provider.params.some(p => p.name === k && secret(p)) ? "" : v])));
      setErase({});
      // The Service connects again with the saved target at once when nothing is lacking (provider_hub `start_if_ready`); no restart is needed.
      const ready = (next.missing_params ?? []).length === 0 && next.prepared !== false;
      setStatus(ready ? "保存しました。この値でつなぎ直しています（再起動は要りません）。" : "保存しました。足りないものがそろうと、この値でつなぎます。");
      return next;
    } catch (error) {
      if (error instanceof ProviderParamError) setErrors({ [error.param]: error.detail });
      else setFailure(messageOf(error));
      setStatus("");
      return undefined;
    }
  }
  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy("save");
    await save();
    setBusy("");
  }
  async function check() {
    setFailure("");
    setBusy("check");
    if (dirty && !(await save())) { setBusy(""); return; }
    setStatus("確認しています…");
    try {
      changed(await providerApi.check(provider.name));
      setStatus("");
    } catch (error) {
      setStatus("");
      setFailure(messageOf(error));
    } finally {
      setBusy("");
    }
  }
  return <form className="provider-target" aria-label="接続先" onSubmit={event => void submit(event)}>
    <h4>接続先</h4>
    {provider.params.length === 0 && (provider.hosts?.length && !provider.synthetic
      ? <p className="muted">このプロバイダーは、キーも接続先の設定も要りません。承認すると使えます（通信する相手は下の「通信する相手」の宣言のとおりです）。</p>
      : <p className="muted">このプロバイダーは、接続先の設定を持ちません。</p>)}
    {optionalOnly && <p className="muted">キーは任意です。入れなくても、承認すると使えます（キーが要る機能、たとえば口座の読み取りや注文は、キーを入れるまで使えません）。</p>}
    {provider.params.map(p => secret(p)
      ? <SecretField key={p.name} param={p} set={!!provider.secrets?.[p.name]} value={draft[p.name] ?? ""} setValue={value => setDraft(d => ({ ...d, [p.name]: value }))}
        erase={!!erase[p.name]} setErase={on => setErase(e => ({ ...e, [p.name]: on }))} error={errors[p.name]} />
      : <Field key={p.name} param={p} value={draft[p.name] ?? ""} set={value => setDraft(d => ({ ...d, [p.name]: value }))} error={errors[p.name]} />)}
    {provider.secrets_locked && <p role="alert">保存してあるAPIキーなどは、このPCでは開けません（別のPCで保存したものです）。入れ直してください。</p>}
    {provider.secrets_not_private && <p role="alert">保存してあるAPIキーなどのファイルが、このPCのほかの利用者や管理者からも読める状態なので、使っていません（控えから手で戻したファイルなど）。上の欄に入れ直すと、本人だけが読める形で保存し直します。</p>}
    {/* A provider with no settings at all (the synthetic ones) logs in nowhere: no word of a gateway. */}
    {(hasSecret || provider.params.length > 0) && <small className="muted">{hasSecret
      ? "APIキーなどの伏せた欄は、このPCにだけ置きます。入れた値は画面に戻しません。"
      : `ログインは、ゲートウェイ（IB Gateway など）の画面で行います。${SHORT_NAME}にはパスワードを入れません。`}</small>}
    <div className="provider-actions">
      {provider.params.length > 0 && <button type="submit" disabled={!dirty || busy !== ""}>保存</button>}
      <button type="button" className="secondary" disabled={busy !== ""} onClick={() => void check()}>接続確認</button>
      {dirty && <small className="muted">保存してから確認します</small>}
    </div>
    {status && <p role="status">{status}</p>}
    {failure && <p role="alert">{failure}</p>}
    {provider.last_check && <CheckLine check={provider.last_check} provider={provider} />}
  </form>;
}

const pairName = (symbol: string) => symbol.replace("_", "/");
const durationText = (seconds: number) => seconds < 90 ? `${Math.max(1, Math.round(seconds))}秒` : `${Math.round(seconds / 60)}分`;
/** The first minute of the UTC day `days` before now, as the API takes it. */
export function daysBack(days: number, now = Date.now()) {
  const d = new Date(now - days * 86_400_000);
  return `${d.toISOString().slice(0, 10)}T00:00:00Z`;
}
const RANGES = [
  { key: "30", label: "直近30日", days: 30 },
  { key: "365", label: "直近1年", days: 365 },
  { key: "all", label: "提供の最初から", days: undefined },
] as const;

/**
 * The first fetch of a provider's currency history (provider.md §3.3, §4). The save is conditional (terms.storable), so the conditions
 * are shown and the person ticks them before the first fetch of a pair; the press is the human confirmation. Batches repeat from where
 * the last one reached until `done`. Nothing here starts the every-minute fetch.
 */
function FxHistory({ provider }: { provider: ProviderItem }) {
  const [datasets, setDatasets] = useState<HistoryDataset[]>();
  const [symbol, setSymbol] = useState("");
  const [range, setRange] = useState<(typeof RANGES)[number]["key"]>("30");
  const [plan, setPlan] = useState<HistoryPlan>();
  const [agreed, setAgreed] = useState(false);
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState<{ rows: number; through: string; done: boolean }>();
  const [failure, setFailure] = useState("");
  const stop = useRef(false);
  const [planned, setPlanned] = useState(0);

  useEffect(() => {
    let live = true;
    providerApi.historyList(provider.name).then(list => {
      if (!live) return;
      const fx = list.datasets.filter(d => d.market === "FX" && d.relation);
      setDatasets(fx);
      const first = fx[0];
      if (first) setSymbol(first.symbols.includes("USD_JPY") ? "USD_JPY" : first.symbols[0] ?? "");
    }).catch(() => { if (live) setDatasets([]); });
    return () => { live = false; };
  }, [provider.name]);

  const dataset = datasets?.[0];
  const from = dataset && (RANGES.find(r => r.key === range)?.days !== undefined
    ? daysBack(RANGES.find(r => r.key === range)!.days!)
    : dataset.granularity?.MIN1?.from ?? undefined);
  const ask = dataset && symbol ? { market: dataset.market, id: dataset.id, symbol, from } : undefined;

  useEffect(() => {
    if (!ask) return;
    let live = true;
    setFailure("");
    providerApi.historyPlan(provider.name, ask).then(p => { if (live) setPlan(p); }).catch(error => { if (live) { setPlan(undefined); setFailure(messageOf(error)); } });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [provider.name, ask?.id, ask?.symbol, ask?.from, planned]);

  if (!dataset) return null;
  const conditional = plan?.storable.value === "CONDITIONAL";
  const needsTerms = conditional && plan?.terms_confirmed === false;
  const storable = plan ? plan.storable.value === "YES" || conditional : false;

  async function fetchAll() {
    if (!ask) return;
    stop.current = false;
    setRunning(true);
    setFailure("");
    // After a stop, the next press goes on from where the last batch reached.
    const resume = progress && !progress.done ? progress : undefined;
    let rows = resume?.rows ?? 0;
    let next: string | undefined = resume?.through ?? ask.from;
    let batch: HistoryBatch | undefined;
    try {
      do {
        batch = await providerApi.historyFetch(provider.name, { ...ask, from: next }, needsTerms);
        rows += batch.rows;
        next = batch.through;
        setProgress({ rows, through: batch.through, done: batch.done });
      } while (!batch.done && !stop.current);
    } catch (error) {
      setFailure(messageOf(error));
    } finally {
      setRunning(false);
      setAgreed(false);
      setPlanned(n => n + 1);
    }
  }

  return <div className="provider-history" role="group" aria-label="為替の履歴">
    <h4>為替の履歴</h4>
    <small className="muted">ふだんは<a href="#setup-fx-follow">為替の対象ペア</a>でペアを選ぶだけで、過去の分も取り込まれます。ここは対象にしないペアを1回だけ取るときに使います。</small>
    <div className="provider-history-ask">
      <label><span>通貨ペア</span>
        <select value={symbol} disabled={running} onChange={e => { setSymbol(e.target.value); setProgress(undefined); }}>
          {dataset.symbols.map(s => <option key={s} value={s}>{pairName(s)}</option>)}
        </select>
      </label>
      <label><span>期間</span>
        <select value={range} disabled={running} onChange={e => { setRange(e.target.value as typeof range); setProgress(undefined); }}>
          {RANGES.map(r => <option key={r.key} value={r.key}>{r.label}</option>)}
        </select>
      </label>
    </div>
    {plan && <p>{pairName(symbol)} の1分足を <span title={clockTitle(plan.from)}>{clock(plan.from)}</span> から今まで取り込みます。要求 {plan.calls} 回・およそ {durationText(plan.seconds)}。{plan.stored_through && <> 保存済みの最後の足は <span title={clockTitle(plan.stored_through)}>{clock(plan.stored_through)}</span>。</>}</p>}
    {plan && !storable && <p role="note">このデータの保存は「{plan.storable.value}」と宣言されているため、取り込めません。</p>}
    {plan && conditional && (needsTerms
      ? <div className="provider-terms" role="group" aria-label="保存の条件">
        <p>このデータは、次の条件で保存できると宣言されています。</p>
        <ul>{(plan.storable.conditions ?? []).map(c => <li key={c}>{c}</li>)}</ul>
        <label className="provider-terms-ok"><input type="checkbox" checked={agreed} disabled={running} onChange={e => setAgreed(e.target.checked)} /> この条件で使います</label>
      </div>
      : <p className="muted"><small>保存の条件（{(plan.storable.conditions ?? []).join("・")}）は、このペアで確かめ済みです。</small></p>)}
    <div className="provider-actions">
      {plan && storable && !running && <button type="button" disabled={needsTerms && !agreed} onClick={() => void fetchAll()}>{needsTerms ? "条件を確かめて取り込む" : "取り込む"}</button>}
      {running && <button type="button" className="secondary" onClick={() => { stop.current = true; }}>止める</button>}
    </div>
    {progress && <p role="status">{progress.done
      ? `${clock(progress.through)} まで取り込みました（${progress.rows.toLocaleString("ja-JP")} 行）。`
      : running ? `取り込んでいます… ${clock(progress.through)} まで（${progress.rows.toLocaleString("ja-JP")} 行）` : `${clock(progress.through)} まで取り込んで止めました（${progress.rows.toLocaleString("ja-JP")} 行）。もう一度押すと続きから取り込みます。`}</p>}
    {failure && <p role="alert">{failure}</p>}
  </div>;
}

/**
 * What the provider's author declares it needs (including the conditions of the data's use) and the hosts it talks to: shown on the detail
 * and again where the approval is confirmed, since the conditions are part of what is approved (旧番号 2171). Facts only, not checked here.
 */
function Declared({ provider }: { provider: ProviderItem }) {
  return <>
    {provider.needs && provider.needs.length > 0 && <p>必要なもの: {provider.needs.join("・")}</p>}
    <p>通信する相手（プロバイダーの作者の宣言。{SHORT_NAME}は確かめておらず、通信を制限していません）: {provider.hosts == null
      ? "書かれていません"
      : provider.hosts.length === 0 ? "外へは出ない、と書かれています" : provider.hosts.map((h, i) => <span key={h}>{i > 0 && "・"}<code>{h}</code></span>)}</p>
  </>;
}

function Facts({ provider }: { provider: ProviderItem }) {
  const spec = provider.spec;
  const c = provider.connection;
  const running = c.state === "READY" || c.state === "RECONNECTING";
  return <div className="provider-facts">
    <Declared provider={provider} />
    {spec
      ? <>
        <p>能力: {spec.capabilities.length ? spec.capabilities.map((n, i) => <span key={n}>{i > 0 && "・"}<code>{n}</code></span>) : "なし"}</p>
        <p>市場: {spec.markets.length ? spec.markets.join("・") : "なし"}</p>
      </>
      : <p className="muted">まだ接続していないため、プロバイダーの宣言（能力・市場）は読んでいません。</p>}
    {/* Only of a provider of accounts or orders: one of market data alone (gmo-coin) has no account to try on. */}
    {(!spec || spec.capabilities.some(c => c.startsWith("account") || c.startsWith("order"))) && <p>実口座で確かめたか: {provider.verified_on_real_account ? "はい" : "いいえ（ペーパーのみ）"}</p>}
    {running && c.instance && <p>プロバイダーは <span title={clockTitle(c.instance.started_at)}>{clock(c.instance.started_at)}</span> から動いています。</p>}
    {running && c.clock_skew_s !== undefined && Math.abs(c.clock_skew_s) > 5 && <p>時計が {Math.abs(Math.round(c.clock_skew_s))} 秒ずれています。</p>}
    {spec?.terms?.summary && <details><summary>詳しい仕様</summary>
      <p>規約: {spec.terms.summary}</p>
      {spec.terms.source && <p className="muted">出典: {spec.terms.source}</p>}
    </details>}
  </div>;
}

function Detail({ provider, back, approve, changed, notice }: {
  provider: ProviderItem; back: () => void; approve: () => void; changed: (p: ProviderItem) => void; notice: string;
}) {
  const view = connectionView(provider);
  const approval = approvalLabel[provider.approval];
  const c = provider.connection;
  return <div className="provider-detail">
    <button type="button" className="link" onClick={back}>← 一覧へ</button>
    <h3>{provider.name}{provider.synthetic && <SyntheticTag />} <small className="muted">{provider.origin === "bundled" ? "標準" : "自分で置いた"}・版 {provider.version}</small></h3>
    {notice && <p role="status">{notice}</p>}
    {provider.synthetic && <p role="note" className="muted">このプロバイダーの値は作った値で、実在の相場ではありません。合成データの間だけ動きます。<Link href="/setup">データ設定</Link>で外せます。</p>}
    <dl className="provider-states">
      <dt>承認</dt><dd>{approval.text}{approval.note && <small className="muted"> {approval.note}</small>}{carriedText(provider) && <small className="muted provider-carried" title={clockTitle(provider.approval_carried!.at)}> {carriedText(provider)}（{clockTitle(provider.approval_carried!.at)}）</small>}</dd>
      <dt>接続</dt><dd>{view.text}{view.note && <small className="muted"> {view.note}</small>}</dd>
    </dl>
    <Operate key={`operate-${provider.name}`} provider={provider} changed={changed} />
    {provider.approval === "CHANGED" && <p role="note">内容が変わりました。もう一度読んで承認してください。</p>}
    {provider.approval === "APPROVED" && (c.state === "ATTENTION" || c.state === "FAILED") && c.reason?.message && <p className="muted">{c.reason.message}</p>}
    <Facts provider={provider} />
    <Launch provider={provider} intro={provider.launch.mode === "spawn" ? "起動コマンド" : "接続先の宛先"} aria={provider.launch.mode === "spawn" ? "起動コマンド" : "接続先の宛先"} />
    {provider.plan && <Plan plan={provider.plan} name={provider.name} />}
    <p className="muted"><small>{provider.launch.mode === "spawn" ? `${SHORT_NAME}が起動します。ここでは書き換えられません。` : provider.plan?.auto_start ? `常駐しているプロバイダーに、${SHORT_NAME}が接続しに行きます。いなければ、上の起動コマンドで${SHORT_NAME}が起動します。ここでは書き換えられません。` : `常駐しているプロバイダーに、${SHORT_NAME}が接続しに行きます。${SHORT_NAME}は起動しません。ここでは書き換えられません。`}</small></p>
    <Fingerprint value={provider.fingerprint} />
    {provider.approval === "APPROVED"
      ? <>
        <Target key={provider.name} provider={provider} changed={changed} />
        {c.state === "READY" && (provider.spec?.markets ?? []).includes("FX") && <FxHistory key={`history-${provider.name}`} provider={provider} />}
      </>
      : <button type="button" onClick={approve}>読んで承認する</button>}
  </div>;
}

function Approve({ provider, shown, back, done }: {
  provider: ProviderItem; shown: string; back: () => void; done: (p: ProviderItem) => void;
}) {
  const [checked, setChecked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const spawn = provider.launch.mode === "spawn";
  const stale = provider.fingerprint !== shown;
  const prepares = !!provider.plan;
  const allow = prepares ? "上の準備（取得と置く場所）と起動を、この指紋のままで行うことを許します"
    : spawn ? "このコマンドを、この指紋のままで起動することを許します" : "この宛先に、この指紋のままで接続することを許します";
  return <div className="provider-approve">
    <h3>承認の確認 <small className="muted">{provider.name}</small></h3>
    <Launch provider={provider} aria={spawn ? "起動コマンド（承認する内容）" : "接続先（承認する内容）"} intro={spawn
      ? `このプロバイダーの起動コマンドは次のとおりです。${SHORT_NAME}がこのコマンドを起動します。`
      : provider.plan?.auto_start ? `このプロバイダーへの接続先は次のとおりです。${SHORT_NAME}はここに接続しに行き、いなければ下の起動コマンドで起動します。`
        : `このプロバイダーへの接続先は次のとおりです。${SHORT_NAME}はここに接続しに行きます（${SHORT_NAME}は起動しません）。`} />
    {provider.plan && <Plan plan={provider.plan} name={provider.name} />}
    <div className="provider-declared" role="group" aria-label="宣言された条件（承認する内容）">
      <h4>宣言された条件</h4>
      <Declared provider={provider} />
    </div>
    {provider.approval === "CHANGED" && provider.approved_fingerprint && <p>前に承認した指紋: <code>{provider.approved_fingerprint}</code></p>}
    <p>{provider.approval === "CHANGED" ? "いまの" : ""}指紋 sha256: <code>{shown}</code></p>
    {stale && <p role="alert">この画面を開いてから、provider.json が変わりました。一覧へ戻って、読み直してください。</p>}
    <label><input type="checkbox" aria-label={allow} checked={checked} onChange={e => setChecked(e.target.checked)} />{allow}</label>
    <div className="provider-actions">
      <button type="button" disabled={!checked || busy || stale} onClick={() => {
        setBusy(true);
        setError("");
        providerApi.approve(provider.name, shown).then(done, e => {
          setError(e instanceof ApiError && e.code === "PROVIDER_FINGERPRINT_STALE" ? "この画面を開いてから、provider.json が変わりました。一覧へ戻って、読み直してください。" : messageOf(e));
        }).finally(() => setBusy(false));
      }}>承認する</button>
      <button type="button" className="secondary" onClick={back}>やめる</button>
    </div>
    <small className="muted">承認は指紋とセットで残ります。ファイルが変わると未承認に戻り、つなぎません。</small>
    {error && <p role="alert">{error}</p>}
  </div>;
}

type View = { page: "list" } | { page: "detail"; name: string } | { page: "approve"; name: string; shown: string };

/** The content of the Providers dialog: list, detail, approval. Reads the list again every few seconds while visible. */
export default function Providers({ changed, initial }: { changed?: (list: ProviderList) => void; /** Opens on this provider's detail. */ initial?: string }) {
  const [list, setList] = useState<ProviderList>();
  const [error, setError] = useState("");
  const [view, setView] = useState<View>(initial ? { page: "detail", name: initial } : { page: "list" });
  const [notice, setNotice] = useState("");
  const [found, setFound] = useState<string[]>([]);
  const [rescanning, setRescanning] = useState(false);
  const alive = useRef(true);

  const apply = (next: ProviderList) => { if (alive.current) { setList(next); setError(""); changed?.(next); } };
  const put = (provider: ProviderItem) => setList(current => {
    if (!current) return current;
    const next = { ...current, providers: current.providers.map(p => p.name === provider.name ? provider : p) };
    changed?.(next);
    return next;
  });

  useEffect(() => {
    alive.current = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      if (document.visibilityState !== "hidden") {
        try { apply(await providerApi.list()); } catch (e) { if (alive.current) setError(messageOf(e)); }
      }
      if (alive.current) timer = setTimeout(() => void poll(), PROVIDER_POLL_MS);
    }
    void poll();
    return () => { alive.current = false; clearTimeout(timer); };
  }, []);

  if (!list) return error ? <p role="alert">{error}</p> : <p role="status">読込中…</p>;
  const find = (name: string) => list.providers.find(p => p.name === name);
  const current = view.page === "list" ? undefined : find(view.name);
  if (view.page !== "list" && !current) return <div><p role="alert">{view.name} は、もう置かれていません。</p><button type="button" className="secondary" onClick={() => setView({ page: "list" })}>← 一覧へ</button></div>;

  if (current && view.page === "approve")
    return <>
      <Approve provider={current} shown={view.shown} back={() => setView({ page: "detail", name: current.name })}
        done={next => { put(next); setNotice(`承認しました（指紋 ${shortFingerprint(next.fingerprint)}）`); setView({ page: "detail", name: next.name }); }} />
    </>;
  if (current && view.page === "detail")
    return <>
      {error && <p role="alert">最後に読めた状態を表示しています。{error}</p>}
      <Detail provider={current} notice={notice} back={() => { setNotice(""); setView({ page: "list" }); }} changed={put}
        approve={() => { setNotice(""); setView({ page: "approve", name: current.name, shown: current.fingerprint }); }} />
    </>;

  return <div className="provider-list">
    <div className="provider-actions">
      <button type="button" className="secondary" disabled={rescanning} onClick={() => {
        setRescanning(true);
        providerApi.rescan().then(next => { apply(next); setFound(next.found_new ?? []); }, e => setError(messageOf(e))).finally(() => setRescanning(false));
      }}>再読み込み</button>
      <small className="muted">置いたファイルを探し直すだけで、プログラムは起動も接続もしません。</small>
    </div>
    {error && <p role="alert">{error}</p>}
    {found.length > 0 && <p role="status">{found.length}件見つかりました（{found.join("・")}）</p>}
    {list.issues && list.issues.length > 0 && <details open>
      <summary>読み込めなかった provider.json が {list.issues.length} 件あります</summary>
      <ul>{list.issues.map((issue, i) => <li key={i}>{issue.message}</li>)}</ul>
    </details>}
    {list.providers.length === 0
      ? <p className="muted">置かれたプロバイダーはまだありません。</p>
      : <div className="asset-scroll" role="region" aria-label="プロバイダー一覧" tabIndex={0}>
        <table className="strategy-table provider-table">
          <thead><tr><th>名前</th><th>出どころ</th><th>版</th><th>承認</th><th>接続</th><th>最終受信</th><th>操作</th></tr></thead>
          <tbody>
            {list.providers.map(p => {
              const approval = approvalLabel[p.approval];
              const view = connectionView(p);
              const summary = valuesSummary(p);
              return <tr key={p.name}>
                <th scope="row">{p.name}{p.synthetic && <SyntheticTag />}{found.includes(p.name) && <small className="provider-new"> 新しい</small>}{summary && <small className="muted provider-values"> {summary}</small>}</th>
                <td>{p.origin === "bundled" ? "標準" : "自分で置いた"}</td>
                <td>{p.version}</td>
                <td>{approval.text}{approval.note && <small className="muted"> {approval.note}</small>}{carriedText(p) && <small className="muted provider-carried" title={clockTitle(p.approval_carried!.at)}> {carriedText(p)}</small>}</td>
                <td>{view.text}{view.note && <small className="muted"> {view.note}</small>}</td>
                <td>{p.connection.last_rx_at && p.approval === "APPROVED" ? <span title={clockTitle(p.connection.last_rx_at)}>{clock(p.connection.last_rx_at)}</span> : "—"}</td>
                <td><button type="button" className="secondary" aria-label={`詳しく（${p.name}）`} onClick={() => { setNotice(""); setView({ page: "detail", name: p.name }); }}>詳しく</button></td>
              </tr>;
            })}
          </tbody>
        </table>
      </div>}
  </div>;
}

/** After the name of a provider whose values are invented (its declaration's `synthetic`): never taken for a real market's. */
function SyntheticTag() {
  return <small className="provider-synthetic" title="このプロバイダーの値は作った値で、実在の相場ではありません">（合成）</small>;
}
