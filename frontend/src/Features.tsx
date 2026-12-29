import { FEATURE_CHECK } from "./screenWords";
import { ListDescription } from "./ListDescription";
import { NotFoundPage } from "./NotFound";
import { useEffect, useRef, useState } from "react";
import {
  ApiError, featureApi, jst,
  type Analysis, type Feature, type FeatureVersion, type Help, type PreviewContext,
} from "./api";
import { DslEditor, ExpandedCalls, FeatureHelp, callExample, functionAt, isCallName } from "./DslEditor";
import { FeaturePreview } from "./FeaturePreview";
import { errorGuidance, scopeLabel } from "./featureLabels";
import Modal from "./Modal";
import { Link, navigate } from "./nav";
import { usePublicDemo } from "./publicDemo";
import "./features.css";
import { useLang } from "./i18n";

const ANALYZE_MS = 250;
const NEW_SOURCE = "input primary c: equity_bar\n";

function messageOf(error: unknown): string {
  if (error instanceof ApiError) return errorGuidance(error.code) ?? error.message;
  return error instanceof Error ? error.message : String(error);
}

/** The expression lines of a source (without `$` and `input` declarations). */
function expressionOf(source: string): string {
  return source.split("\n").filter(line => !/^\s*(\$|input\s)/.test(line)).join("\n").trim();
}

function useFeatures() {
  const [features, setFeatures] = useState<Feature[]>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    featureApi.list().then(v => { if (active) setFeatures(v.features); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, []);
  return { features, error };
}

/** The Preview context, read once per screen. */
function useContext() {
  const [state, setState] = useState<{ context: PreviewContext }>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    featureApi.context().then(v => { if (active) setState(v); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, []);
  return { context: state?.context, error };
}

/** The backend's analysis of `source`, debounced; an answer for older text is dropped. */
function useAnalysis(source: string | undefined, delay = ANALYZE_MS) {
  const [state, setState] = useState<{ source: string; analysis?: Analysis; error?: string }>();
  useEffect(() => {
    if (source === undefined) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      featureApi.analyze(source, controller.signal)
        .then(analysis => { if (!controller.signal.aborted) setState({ source, analysis }); })
        .catch(e => { if (!controller.signal.aborted) setState({ source, error: messageOf(e) }); });
    }, delay);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [source]);
  return state?.source === source ? state : undefined;
}

function FeatureList() {
  const { features, error } = useFeatures();
  const [showHidden, setShowHidden] = useState(false);
  const rows: FeatureVersion[] = (features ?? []).flatMap(f => {
    if (showHidden) return [...f.versions].reverse();
    const visible = f.versions.filter(v => !v.hidden);
    return visible.length ? [visible[visible.length - 1]] : [];
  });
  return <div className="feature-page">
    <div className="section-heading">
      <h1>分析指標</h1>
      <button type="button" onClick={() => navigate("/features/new")}>新しい分析指標</button>
    </div>
    <section aria-label="分析指標の一覧">
      <label className="feature-toggle"><input type="checkbox" checked={showHidden} onChange={e => setShowHidden(e.target.checked)} /> 非表示にした版も表示</label>
      {error && <p role="alert">{error}</p>}
      {!features && !error && <p role="status">読み込んでいます…</p>}
      {features && rows.length === 0 && <p>保存した分析指標はありません。「新しい分析指標」から計算式を入力してください。</p>}
      {rows.length > 0 && <div className="asset-scroll"><table className="feature-list">
        <thead><tr><th>名前</th><th>説明</th><th>計算式</th><th>版</th></tr></thead>
        <tbody>{rows.map(v => {
          const latest = features!.find(f => f.feature_id === v.feature_id)!.versions.at(-1)!.version;
          return <tr key={`${v.feature_id}/${v.version}`}>
            <td><Link href={`/features/${encodeURIComponent(v.feature_id)}/${v.version}`}>{v.name}</Link>{v.hidden && <small> （非表示）</small>}</td>
            <td><ListDescription text={v.description} /></td>
            <td><code className="feature-expression">{expressionOf(v.source)}</code></td>
            <td>版{v.version}{v.version === latest ? <small>（最新）</small> : <small>（最新は版{latest}）</small>}</td>
          </tr>;
        })}</tbody>
      </table></div>}
    </section>
  </div>;
}

/** A long or several-line description opens from its first line, so a narrow column does not make the row tall. */
function FeatureDetail({ featureId, version }: { featureId: string; version: number }) {
  const { features, error } = useFeatures();
  const { context, error: contextError } = useContext();
  const feature = features?.find(f => f.feature_id === featureId);
  const saved = feature?.versions.find(v => v.version === version);
  const analysis = useAnalysis(saved?.source, 0);
  const [confirming, setConfirming] = useState(false);
  const [hideError, setHideError] = useState("");
  // The public demo saves and hides nothing (403): its samples are opened, rewritten and tried there, not kept.
  const publicDemo = usePublicDemo();
  const opener = useRef<HTMLElement | null>(null);
  if (error) return <p role="alert">{error}</p>;
  if (!features) return <p role="status">読み込んでいます…</p>;
  if (!feature || !saved) return <section className="state"><h1>見つかりません</h1><p>指定した分析指標の版はありません。</p><Link href="/features">一覧へ戻る</Link></section>;

  async function hide() {
    setHideError("");
    try {
      await featureApi.hide(featureId, version);
      setConfirming(false);
      navigate("/features");
    } catch (e) { setHideError(messageOf(e)); }
  }

  return <div className="feature-page">
    <p><Link href="/features">← 一覧へ戻る</Link></p>
    <div className="section-heading">
      <h1>{saved.name}</h1>
      <div className="feature-actions">
        <button type="button" onClick={() => navigate(`/features/${encodeURIComponent(featureId)}/${version}/edit`)}>{publicDemo ? "書き換えて試す" : "編集"}</button>
        {!saved.hidden && !publicDemo && <button type="button" className="secondary" onClick={e => { opener.current = e.currentTarget; setConfirming(true); }}>非表示にする</button>}
      </div>
    </div>
    <section aria-label="保存した定義">
      <label>版<select aria-label="版" value={version} onChange={e => navigate(`/features/${encodeURIComponent(featureId)}/${e.target.value}`)}>
        {[...feature.versions].reverse().map(v => <option key={v.version} value={v.version}>版{v.version}（{jst(v.saved_at)}）{v.hidden ? " 非表示" : ""}</option>)}
      </select></label>
      {saved.hidden && <p className="muted">この版は一覧で非表示です。</p>}
      <dl className="feature-definition">
        <dt>説明</dt><dd>{saved.description || "—"}</dd>
        <dt>用途</dt><dd>{saved.purpose || "—"}</dd>
        <dt>出力</dt><dd>{analysis?.analysis?.output ? `${scopeLabel(analysis.analysis.output.scope)}の値（${analysis.analysis.output.type_label}）` : "—"}</dd>
        <dt>計算式と使うデータ</dt><dd><pre className="feature-source">{saved.source}</pre></dd>
      </dl>
      <section aria-label="式からの呼び出し">
        <h2>式から呼ぶ</h2>
        {!isCallName(saved.name)
          ? <p className="muted">この名前は英数字と <code>_</code> でないため、式から名前で呼べません。呼ぶには、名前を英数字と <code>_</code> にした新しい版を保存してください。</p>
          : analysis?.analysis && <>
            <ul>
              {!saved.hidden && feature.versions.filter(v => !v.hidden).at(-1)?.version === version && <li>最新の版を読む: <code>{callExample(saved.name, analysis.analysis.inputs, analysis.analysis.parameters, "strategy")}</code></li>}
              <li>この版を指定する: <code>{callExample(saved.name, analysis.analysis.inputs, analysis.analysis.parameters, "strategy", version)}</code></li>
            </ul>
            <details className="strategy-field-note"><summary>説明</summary><p className="muted">StrategyやQQLの式に、名前で書いて呼べます。入力は呼ぶ側の名前で順に、parameter は <code>名前=値</code> で渡します（省略すると保存した値）。呼び出しは実行前にこの計算式へ展開され、手で書いた式と同じ計算になります。</p><p className="muted">版を指定しない呼び出しは常に最新の版を読みます。この分析指標を新しい版に保存すると、それを呼ぶStrategyの動きも変わります。</p></details>
          </>}
      </section>
      {analysis?.analysis && analysis.analysis.diagnostics.length > 0 && <p role="alert">{errorGuidance("FEATURE_DEFINITION_INVALID")}（{analysis.analysis.diagnostics[0].code}）</p>}
    </section>
    {contextError && <p role="alert">{contextError}</p>}
    <FeaturePreview
      source={{ feature_id: featureId, version }}
      analysis={analysis?.analysis}
      context={context}
    />
    {confirming && <Modal title={`「${saved.name}」を非表示`} close={() => setConfirming(false)} opener={opener.current}>
      <p>「{saved.name}」の版{version}を一覧から非表示にします。</p>
      <details className="strategy-field-note"><summary>説明</summary><p className="muted">保存した計算式は消えません（物理削除ではありません）。「非表示にした版も表示」で一覧に出し、開くことができます。</p></details>
      {hideError && <p role="alert">{hideError}</p>}
      <div className="feature-actions">
        <button type="button" className="secondary" onClick={() => setConfirming(false)}>キャンセル</button>
        <button type="button" onClick={() => void hide()}>非表示にする</button>
      </div>
    </Modal>}
  </div>;
}

type Naming = { name: string; description: string; purpose: string };

function FeatureEditor({ base }: { base?: { featureId: string; version: number } }) {
  const { features, error: listError } = useFeatures();
  const saved = base ? features?.find(f => f.feature_id === base.featureId)?.versions.find(v => v.version === base.version) : undefined;
  const { context, error: contextError } = useContext();
  const [help, setHelp] = useState<Help>();
  const [helpError, setHelpError] = useState("");
  const [source, setSource] = useState<string>();
  const [naming, setNaming] = useState<Naming>({ name: "", description: "", purpose: "" });
  const edited = useRef(new Set<keyof Naming>());
  const [caret, setCaret] = useState(0);
  const [confirming, setConfirming] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [busy, setBusy] = useState(false);
  const opener = useRef<HTMLElement | null>(null);
  const publicDemo = usePublicDemo();

  const lang = useLang();
  useEffect(() => {
    let active = true;
    featureApi.help(lang).then(v => { if (active) setHelp(v); }).catch(e => { if (active) setHelpError(messageOf(e)); });
    return () => { active = false; };
  }, [lang]);
  // The text starts from the saved version being edited, or the template.
  useEffect(() => {
    if (source !== undefined) return;
    if (!base) setSource(NEW_SOURCE);
    else if (saved) {
      setSource(saved.source);
      setNaming({ name: saved.name, description: saved.description, purpose: saved.purpose });
      edited.current = new Set(["name", "description", "purpose"]);
    }
  }, [saved, base, source]);

  const current = useAnalysis(source);
  const analysis = current?.analysis;
  // Name and description follow the draft until the user edits them.
  useEffect(() => {
    const draft = analysis?.draft;
    if (!draft) return;
    setNaming(n => ({
      ...n,
      ...(edited.current.has("name") ? {} : { name: draft.name }),
      ...(edited.current.has("description") ? {} : { description: draft.description }),
    }));
  }, [analysis?.draft?.name, analysis?.draft?.description]);

  if (base && listError) return <p role="alert">{listError}</p>;
  if (base && features && !saved) return <section className="state"><h1>見つかりません</h1><p>指定した分析指標の版はありません。</p><Link href="/features">一覧へ戻る</Link></section>;
  if (source === undefined) return <p role="status">読み込んでいます…</p>;

  const back = base ? `/features/${encodeURIComponent(base.featureId)}/${base.version}` : "/features";
  // Before any expression is written, the empty expression is guidance, not an error on the field.
  const noExpression = expressionOf(source) === "";
  const diagnostics = (analysis?.diagnostics ?? []).filter(d => !(noExpression && d.code === "DSL_EMPTY_EXPRESSION"));
  const blocking = analysis ? [...analysis.diagnostics, ...analysis.save_diagnostics] : [];
  const canSave = Boolean(analysis && !blocking.length && naming.name.trim());

  function edit(field: keyof Naming, value: string) {
    edited.current.add(field);
    setNaming(n => ({ ...n, [field]: value }));
  }

  function insert(text: string) {
    const at = Math.min(caret, source!.length);
    setSource(source!.slice(0, at) + text + source!.slice(at));
    setCaret(at + text.length);
  }

  async function save() {
    setBusy(true);
    setSaveError("");
    try {
      const created = await featureApi.save({
        ...(base ? { feature_id: base.featureId } : {}),
        name: naming.name.trim(), description: naming.description.trim(), purpose: naming.purpose.trim(),
        source: source!, human_confirmed: true,
      });
      setConfirming(false);
      navigate(`/features/${encodeURIComponent(created.feature_id)}/${created.version}`);
    } catch (e) { setSaveError(messageOf(e)); } finally { setBusy(false); }
  }

  return <div className="feature-page">
    <p><Link href={back}>{base ? "← 詳細へ戻る" : "← 一覧へ戻る"}</Link></p>
    <h1>{base ? `「${saved?.name ?? ""}」を${publicDemo ? "書き換えて試す" : "編集"}` : publicDemo ? "分析指標を書いて試す" : "分析指標を追加"}</h1>
    <p className="muted">{publicDemo ? `公開デモでは保存しません。計算式を書き換えると、診断と${FEATURE_CHECK}を架空の日本株で確かめられます。`
      : base ? `版${base.version}をもとに編集します。保存すると新しい版になり、元の版は変わりません。` : `計算式を入力すると、診断と${FEATURE_CHECK}を確認できます。`}</p>
    <div className="feature-workbench">
      <section className="feature-editor" aria-label="計算式">
        <h2>計算式と使うデータ</h2>
        <DslEditor value={source} onChange={setSource} help={help} diagnostics={diagnostics} onCursor={setCaret} />
        {noExpression && <p role="status" className="feature-guidance">1行目の <code>input</code> の次の行に計算式を書いてください（例 <code>rolling_mean(c.close, 20)</code>）。Helpの関数の「挿入」でも入ります。式を書くと診断と{FEATURE_CHECK}が出ます。</p>}
        {current?.error && <p role="alert">{current.error}</p>}
        <div aria-live="polite" className="feature-analysis">
          {!analysis && <p role="status" className="muted">解析しています…</p>}
          {analysis?.output && <p>出力: {scopeLabel(analysis.output.scope)}の{analysis.output.kind === "condition" ? "条件" : "値"}（<code>{analysis.output.type_label}</code>）
            {analysis.output.aggregate && " · 日ごとに採用・除外件数を返します"}</p>}
          {analysis && analysis.fields.length > 0 && <p className="muted">使うデータ: {analysis.fields.map(f => <code key={f}>{f} </code>)}</p>}
          {analysis && analysis.warmup_observations !== null && <p className="muted">計算に必要な過去の観測: {analysis.warmup_observations === 0 ? "当日のみ" : `当日＋過去${analysis.warmup_observations}観測`}{analysis.reads_from_start && "（start= を指定した関数は、その日から当日までの観測も使う）"}</p>}
          {analysis && <ExpandedCalls calls={analysis.calls} />}
          {analysis && analysis.save_diagnostics.length > 0 && <ul aria-label="保存できない理由">{analysis.save_diagnostics.map(d => <li key={d.code}>{d.message} <small>{d.code}</small></li>)}</ul>}
        </div>
        {!publicDemo && <section className="feature-save-fields" aria-label="保存する情報">
          <h3>保存する情報</h3>
          <p className="muted">名前と説明は計算式から下書きします。手で直した欄はそのまま残ります。</p>
          <label>名前<input aria-label="名前" value={naming.name} onChange={e => edit("name", e.target.value)} /></label>
          <label>説明<textarea aria-label="説明" value={naming.description} onChange={e => edit("description", e.target.value)} /></label>
          <label>用途<input aria-label="用途" value={naming.purpose} onChange={e => edit("purpose", e.target.value)} /></label>
          <button type="button" disabled={!canSave} onClick={e => { opener.current = e.currentTarget; setConfirmed(false); setSaveError(""); setConfirming(true); }}>保存内容を確認</button>
          {!canSave && analysis && !naming.name.trim() && <p className="muted">保存には名前が必要です。</p>}
        </section>}
        <button type="button" className="link skip-link inline" onClick={() => { const preview = document.getElementById("feature-preview"); preview?.focus(); preview?.scrollIntoView({ block: "start" }); }}>Helpを飛ばして{FEATURE_CHECK}へ移動</button>
      </section>
      <FeatureHelp help={help} focus={functionAt(source, caret, help)} onInsert={insert} />
    </div>
    {helpError && <p role="alert">Helpを取得できません: {helpError}</p>}
    {contextError && <p role="alert">{contextError}</p>}
    <FeaturePreview
      source={analysis && !analysis.diagnostics.length ? { source } : undefined}
      analysis={analysis}
      context={context}
    />
    {confirming && <Modal title="保存内容の確認" close={() => setConfirming(false)} opener={opener.current}>
      <dl className="feature-definition">
        <dt>名前</dt><dd>{naming.name.trim()}</dd>
        <dt>説明</dt><dd>{naming.description.trim() || "—"}</dd>
        <dt>用途</dt><dd>{naming.purpose.trim() || "—"}</dd>
        <dt>計算式と使うデータ</dt><dd><pre className="feature-source">{source}</pre></dd>
      </dl>
      <p className="muted">{base ? `版${base.version}はそのまま残り、新しい版として保存します。` : "新しい分析指標の最初の版として保存します。"}</p>
      <label><input type="checkbox" checked={confirmed} onChange={e => setConfirmed(e.target.checked)} /> 入力した内容を確認し、保存を承認する</label>
      {saveError && <p role="alert">{saveError}</p>}
      <div className="feature-actions">
        <button type="button" className="secondary" onClick={() => setConfirming(false)}>キャンセル</button>
        <button type="button" disabled={!confirmed || busy} onClick={() => void save()}>分析指標を保存</button>
      </div>
    </Modal>}
  </div>;
}

/** The 分析指標 screen: `/features`, `/features/new`, `/features/{id}/{version}[/edit]`. */
export default function Features({ path }: { path: string }) {
  const parts = path.split("/").filter(Boolean).slice(1).map(decodeURIComponent);
  if (parts.length === 0) return <FeatureList />;
  if (parts.length === 1 && parts[0] === "new") return <FeatureEditor />;
  const version = Number(parts[1]);
  if (parts.length >= 2 && Number.isInteger(version) && version > 0) {
    if (parts.length === 2) return <FeatureDetail key={`${parts[0]}/${version}`} featureId={parts[0]} version={version} />;
    if (parts.length === 3 && parts[2] === "edit") return <FeatureEditor key={`${parts[0]}/${version}`} base={{ featureId: parts[0], version }} />;
  }
  return <NotFoundPage />;
}
