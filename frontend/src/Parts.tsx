import { NotFoundPage } from "./NotFound";
import { ListDescription } from "./ListDescription";
import { useEffect, useRef, useState } from "react";
import { ApiError, featureApi, jst, partApi, type Help, type Part, type PartAnalysis, type PartExport, type PartVersion } from "./api";
import { DslEditor, FeatureHelp, functionAt } from "./DslEditor";
import Modal from "./Modal";
import { Link, navigate } from "./nav";
import "./features.css";
import { useLang } from "./i18n";

const ANALYZE_MS = 250;
const NEW_SOURCE = "$N: 20\ninput primary s: equity_bar\nhigh = rolling_max(s.adj_close, $N)\nexport high\n";

function messageOf(error: unknown): string {
  return error instanceof ApiError || error instanceof Error ? error.message : String(error);
}

/** The input aliases and the `$name: value` parameters a part's source declares (what a `use` line passes). */
export function declared(source: string): { inputs: string[]; parameters: { name: string; value: string }[] } {
  const inputs: string[] = [];
  const parameters: { name: string; value: string }[] = [];
  for (const line of source.split("\n")) {
    const input = /^\s*input\s+(?:primary\s+)?([A-Za-z_]\w*)\s*:/.exec(line);
    if (input) inputs.push(input[1]);
    const parameter = /^\s*\$([A-Za-z_]\w*)\s*:\s*([^#]*?)\s*(?:#.*)?$/.exec(line);
    if (parameter) parameters.push({ name: parameter[1], value: parameter[2] });
  }
  return { inputs, parameters };
}

/** A `use` line that calls this version of a part with its own defaults; `pinned` writes the version (`部品@2`), otherwise the latest is read. */
export function useExample(v: PartVersion, pinned: boolean): string {
  const { inputs, parameters } = declared(v.source);
  const args = [...inputs, ...parameters.map(p => `${p.name}=${p.value}`)].join(", ");
  return `use ${v.name}${pinned ? `@${v.version}` : ""}(${args}) as p`;
}

/** The latest version that is not hidden (what a `use` without a version reads), if there is one. */
export const latestShown = (part: Part): PartVersion | undefined => [...part.versions].reverse().find(v => !v.hidden);

function usePartList() {
  const [parts, setParts] = useState<Part[]>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    partApi.list().then(v => { if (active) setParts(v.parts); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, []);
  return { parts, error };
}

/** The backend's analysis of a part's source, debounced; an answer for older text is dropped. */
function usePartAnalysis(source: string | undefined, delay = ANALYZE_MS) {
  const [state, setState] = useState<{ source: string; analysis?: PartAnalysis; error?: string }>();
  useEffect(() => {
    if (source === undefined) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      partApi.analyze(source, controller.signal)
        .then(analysis => { if (!controller.signal.aborted) setState({ source, analysis }); })
        .catch(e => { if (!controller.signal.aborted) setState({ source, error: messageOf(e) }); });
    }, delay);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [source]);
  return state?.source === source ? state : undefined;
}

/** The names a part hands out; one that reads the position can only be used where the position is known. */
export function ExportList({ exports }: { exports: PartExport[] }) {
  if (exports.length === 0) return <>—</>;
  return <ul className="part-exports">{exports.map(e => <li key={e.name}>
    <code>{e.name}</code>
    {e.reads_position && <small>（保有を読む。exit_held・exit1〜exit4の中でだけ使えます）</small>}
    {e.parameters.length > 0 && <small>（使う parameter: {e.parameters.map(p => `$${p}`).join("・")}）</small>}
  </li>)}</ul>;
}

function PartList() {
  const { parts, error } = usePartList();
  const [showHidden, setShowHidden] = useState(false);
  const rows = (parts ?? []).flatMap(p => {
    if (showHidden) return [...p.versions].reverse();
    const v = latestShown(p);
    return v ? [v] : [];
  });
  return <div className="feature-page">
    <div className="section-heading">
      <h1>部品</h1>
      <button type="button" onClick={() => navigate("/parts/new")}>新しい部品</button>
    </div>
    <p className="muted">よく使う変数のまとまりに名前を付けて保存し、Strategyのスクリプトから <code>use</code> で呼びます。</p>
    <section aria-label="部品の一覧">
      <label className="feature-toggle"><input type="checkbox" checked={showHidden} onChange={e => setShowHidden(e.target.checked)} /> 非表示にした版も表示</label>
      {error && <p role="alert">{error}</p>}
      {!parts && !error && <p role="status">読み込んでいます…</p>}
      {parts && rows.length === 0 && <p>保存した部品はありません。「新しい部品」から書いてください。</p>}
      {rows.length > 0 && <div className="asset-scroll"><table className="feature-list part-list">
        <thead><tr><th>名前</th><th>説明</th><th>公開する名前</th><th>版</th></tr></thead>
        <tbody>{rows.map(v => {
          const part = parts!.find(p => p.part_id === v.part_id)!;
          const latest = latestShown(part)?.version;
          return <tr key={`${v.part_id}/${v.version}`}>
            <td><Link href={`/parts/${encodeURIComponent(v.part_id)}/${v.version}`}>{v.name}</Link>{v.hidden && <small> （非表示）</small>}</td>
            <td><ListDescription text={v.description} /></td>
            <td><ExportList exports={v.exports} /></td>
            <td>版{v.version}{v.version === latest ? <small>（最新）</small> : latest ? <small>（最新は版{latest}）</small> : null}</td>
          </tr>;
        })}</tbody>
      </table></div>}
    </section>
  </div>;
}

function PartDetail({ partId, version }: { partId: string; version: number }) {
  const { parts, error } = usePartList();
  const part = parts?.find(p => p.part_id === partId);
  const saved = part?.versions.find(v => v.version === version);
  const [confirming, setConfirming] = useState(false);
  const [hideError, setHideError] = useState("");
  const opener = useRef<HTMLElement | null>(null);
  if (error) return <p role="alert">{error}</p>;
  if (!parts) return <p role="status">読み込んでいます…</p>;
  if (!part || !saved) return <section className="state"><h1>見つかりません</h1><p>指定した部品の版はありません。</p><Link href="/parts">一覧へ戻る</Link></section>;
  const latest = latestShown(part)?.version;

  async function hide() {
    setHideError("");
    try {
      await partApi.hide(partId, version);
      setConfirming(false);
      navigate("/parts");
    } catch (e) { setHideError(messageOf(e)); }
  }

  return <div className="feature-page">
    <p><Link href="/parts">← 一覧へ戻る</Link></p>
    <div className="section-heading">
      <h1>{saved.name}</h1>
      <div className="feature-actions">
        <button type="button" onClick={() => navigate(`/parts/${encodeURIComponent(partId)}/${version}/edit`)}>編集</button>
        {!saved.hidden && <button type="button" className="secondary" onClick={e => { opener.current = e.currentTarget; setConfirming(true); }}>非表示にする</button>}
      </div>
    </div>
    <section aria-label="保存した定義">
      <label>版<select aria-label="版" value={version} onChange={e => navigate(`/parts/${encodeURIComponent(partId)}/${e.target.value}`)}>
        {[...part.versions].reverse().map(v => <option key={v.version} value={v.version}>版{v.version}（{jst(v.saved_at)}）{v.hidden ? " 非表示" : ""}</option>)}
      </select></label>
      {saved.hidden && <p className="muted">この版は一覧で非表示です。版を書いた <code>use</code> からは読めます。</p>}
      <dl className="feature-definition">
        <dt>説明</dt><dd>{saved.description || "—"}</dd>
        <dt>公開する名前</dt><dd><ExportList exports={saved.exports} /></dd>
        <dt>スクリプトの断片</dt><dd><pre className="feature-source">{saved.source}</pre></dd>
      </dl>
      <section aria-label="スクリプトから呼ぶ">
        <h2>スクリプトから呼ぶ</h2>
        <ul>
          {!saved.hidden && latest === version && <li>最新の版を読む: <code>{useExample(saved, false)}</code></li>}
          <li>この版を指定する: <code>{useExample(saved, true)}</code></li>
        </ul>
        <p className="muted">呼んだあとは、公開する名前を <code>p.{saved.exports[0]?.name ?? "名前"}</code> のように読みます。</p>
        <details className="strategy-field-note"><summary>説明</summary>
          <p className="muted">入力は呼ぶ側の別名で順に、parameter は <code>名前=値</code> で渡します（省略すると、この部品に書いた値）。呼び出しは実行前に展開され、同じ変数を手で書いたスクリプトと同じ計算になります。</p>
          <p className="muted">版を書かない呼び出しは、いつも最新の版（非表示でない版）を読みます。この部品を新しい版に保存すると、版を書いていない呼び出しを持つStrategyの動きも変わります。</p>
        </details>
      </section>
    </section>
    {confirming && <Modal title={`「${saved.name}」を非表示`} close={() => setConfirming(false)} opener={opener.current}>
      <p>「{saved.name}」の版{version}を一覧から非表示にします。</p>
      <details className="strategy-field-note"><summary>説明</summary><p className="muted">保存した内容は消えません（物理削除ではありません）。版を書かない呼び出しはこの版を読まなくなり、<code>@{version}</code> と書いた呼び出しは読めます。</p></details>
      {hideError && <p role="alert">{hideError}</p>}
      <div className="feature-actions">
        <button type="button" className="secondary" onClick={() => setConfirming(false)}>キャンセル</button>
        <button type="button" onClick={() => void hide()}>非表示にする</button>
      </div>
    </Modal>}
  </div>;
}

function PartEditor({ base }: { base?: { partId: string; version: number } }) {
  const { parts, error: listError } = usePartList();
  const saved = base ? parts?.find(p => p.part_id === base.partId)?.versions.find(v => v.version === base.version) : undefined;
  const [help, setHelp] = useState<Help>();
  const [source, setSource] = useState<string>();
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [caret, setCaret] = useState(0);
  const [confirming, setConfirming] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [busy, setBusy] = useState(false);
  const opener = useRef<HTMLElement | null>(null);

  const lang = useLang();
  useEffect(() => {
    let active = true;
    featureApi.help(lang).then(v => { if (active) setHelp(v); }).catch(() => {});
    return () => { active = false; };
  }, [lang]);
  useEffect(() => {
    if (source !== undefined) return;
    if (!base) setSource(NEW_SOURCE);
    else if (saved) { setSource(saved.source); setName(saved.name); setDescription(saved.description); }
  }, [saved, base, source]);

  const current = usePartAnalysis(source);
  const analysis = current?.analysis;
  if (base && listError) return <p role="alert">{listError}</p>;
  if (base && parts && !saved) return <section className="state"><h1>見つかりません</h1><p>指定した部品の版はありません。</p><Link href="/parts">一覧へ戻る</Link></section>;
  if (source === undefined) return <p role="status">読み込んでいます…</p>;

  const back = base ? `/parts/${encodeURIComponent(base.partId)}/${base.version}` : "/parts";
  const nameOk = /^[A-Za-z][A-Za-z0-9]*(?:_[A-Za-z0-9]+)*$/.test(name.trim()) && !name.includes("__");
  const canSave = Boolean(analysis && analysis.diagnostics.length === 0 && analysis.exports.length > 0 && nameOk);

  function insert(text: string) {
    const at = Math.min(caret, source!.length);
    setSource(source!.slice(0, at) + text + source!.slice(at));
    setCaret(at + text.length);
  }

  async function save() {
    setBusy(true);
    setSaveError("");
    try {
      const created = await partApi.save({ ...(base ? { part_id: base.partId } : {}), name: name.trim(), description: description.trim(), source: source! });
      setConfirming(false);
      navigate(`/parts/${encodeURIComponent(created.part_id)}/${created.version}`);
    } catch (e) { setSaveError(messageOf(e)); } finally { setBusy(false); }
  }

  return <div className="feature-page">
    <p><Link href={back}>{base ? "← 詳細へ戻る" : "← 一覧へ戻る"}</Link></p>
    <h1>{base ? `「${saved?.name ?? ""}」を編集` : "部品を追加"}</h1>
    <p className="muted">{base ? `版${base.version}をもとに編集します。保存すると新しい版になり、元の版は変わりません。` : "スクリプトの断片を書きます。診断と、公開する名前を確かめられます。"}</p>
    <div className="feature-workbench">
      <section className="feature-editor" aria-label="スクリプトの断片">
        <h2>スクリプトの断片</h2>
        <DslEditor label="部品のスクリプト" value={source} onChange={setSource} help={help} diagnostics={analysis?.diagnostics ?? []} onCursor={setCaret} rows={10} />
        <details className="strategy-field-note"><summary>書き方</summary>
          <p className="muted">書けるのは、<code>$名前: 値</code>（parameter）、<code>input primary 別名: equity_bar</code>（入力）、<code>名前 = 式</code>（変数）、<code>export 名前, …</code>（公開する名前）と、<code>@comment</code> などの注記だけです。<code>entry</code>・<code>exit</code>・<code>import</code>・<code>snapshot</code>・<code>track</code>・<code>chart</code>・<code>universe</code>・<code>use</code> は書けず、部品が別の部品を呼ぶこともできません。</p>
        </details>
        {current?.error && <p role="alert">{current.error}</p>}
        <div aria-live="polite" className="feature-analysis">
          {!analysis && !current?.error && <p role="status" className="muted">解析しています…</p>}
          {analysis && <><p>公開する名前:</p><ExportList exports={analysis.exports} />
            {analysis.exports.length === 0 && analysis.diagnostics.length === 0 && <p className="muted">まだ公開する名前がありません。<code>export 名前</code> の行を書いてください。</p>}</>}
        </div>
        <section className="feature-save-fields" aria-label="保存する情報">
          <h3>保存する情報</h3>
          <label>名前<input aria-label="名前" value={name} readOnly={Boolean(base)} onChange={e => setName(e.target.value)} /></label>
          <p className="muted">{base ? "名前は版が変わっても同じです（スクリプトの use で呼ばれているため）。" : "スクリプトから use 名前 で呼ぶ名前です。英数字と _ で書き、数字で始めず、__ を含めません。保存したあとは変えられません。"}</p>
          {!base && name.trim() !== "" && !nameOk && <p role="alert">名前は英数字と _ で書き、数字で始めず、__ を含めず、_ で終えません。</p>}
          <label>説明<textarea aria-label="説明" value={description} onChange={e => setDescription(e.target.value)} /></label>
          <button type="button" disabled={!canSave} onClick={e => { opener.current = e.currentTarget; setConfirmed(false); setSaveError(""); setConfirming(true); }}>保存内容を確認</button>
          {!canSave && analysis && analysis.diagnostics.length === 0 && !nameOk && <p className="muted">保存には名前が必要です。</p>}
        </section>
      </section>
      <FeatureHelp help={help} focus={functionAt(source, caret, help)} onInsert={insert} />
    </div>
    {confirming && <Modal title="保存内容の確認" close={() => setConfirming(false)} opener={opener.current}>
      <dl className="feature-definition">
        <dt>名前</dt><dd>{name.trim()}</dd>
        <dt>説明</dt><dd>{description.trim() || "—"}</dd>
        <dt>公開する名前</dt><dd><ExportList exports={analysis?.exports ?? []} /></dd>
        <dt>スクリプトの断片</dt><dd><pre className="feature-source">{source}</pre></dd>
      </dl>
      <p className="muted">{base ? `版${base.version}はそのまま残り、新しい版として保存します。版を書かない呼び出しは、この新しい版を読むようになります。` : "新しい部品の最初の版として保存します。"}</p>
      <label><input type="checkbox" checked={confirmed} onChange={e => setConfirmed(e.target.checked)} /> 入力した内容を確認し、保存を承認する</label>
      {saveError && <p role="alert">{saveError}</p>}
      <div className="feature-actions">
        <button type="button" className="secondary" onClick={() => setConfirming(false)}>キャンセル</button>
        <button type="button" disabled={!confirmed || busy} onClick={() => void save()}>部品を保存</button>
      </div>
    </Modal>}
  </div>;
}

/** The 部品 screen: `/parts`, `/parts/new`, `/parts/{id}/{version}[/edit]`. */
export default function Parts({ path }: { path: string }) {
  const segments = path.split("/").filter(Boolean).slice(1).map(decodeURIComponent);
  if (segments.length === 0) return <PartList />;
  if (segments.length === 1 && segments[0] === "new") return <PartEditor />;
  const version = Number(segments[1]);
  if (segments.length >= 2 && Number.isInteger(version) && version > 0) {
    if (segments.length === 2) return <PartDetail key={`${segments[0]}/${version}`} partId={segments[0]} version={version} />;
    if (segments.length === 3 && segments[2] === "edit") return <PartEditor key={`${segments[0]}/${version}`} base={{ partId: segments[0], version }} />;
  }
  return <NotFoundPage />;
}
