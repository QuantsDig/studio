import { NotFoundPage } from "./NotFound";
import { ListDescription } from "./ListDescription";
import { useEffect, useRef, useState } from "react";
import { ApiError, featureApi, jst, partApi, type Help, type Part, type PartAnalysis, type PartExport, type PartVersion } from "./api";
import { DslEditor, FeatureHelp, functionAt } from "./DslEditor";
import Modal from "./Modal";
import { Link, navigate } from "./nav";
import "./features.css";
import { useLang, useT } from "./i18n";
import { tn } from "./i18n/nodes";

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
  const t = useT();
  if (exports.length === 0) return <>—</>;
  return <ul className="part-exports">{exports.map(e => <li key={e.name}>
    <code>{e.name}</code>
    {e.reads_position && <small>{t("part.reads")}</small>}
    {e.parameters.length > 0 && <small>{t("part.usesParams", { list: e.parameters.map(p => `$${p}`).join(t("part.sep")) })}</small>}
  </li>)}</ul>;
}

function PartList() {
  const t = useT();
  const { parts, error } = usePartList();
  const [showHidden, setShowHidden] = useState(false);
  const rows = (parts ?? []).flatMap(p => {
    if (showHidden) return [...p.versions].reverse();
    const v = latestShown(p);
    return v ? [v] : [];
  });
  return <div className="feature-page">
    <div className="section-heading">
      <h1>{t("part.title")}</h1>
      <button type="button" onClick={() => navigate("/parts/new")}>{t("part.new")}</button>
    </div>
    <p className="muted">{tn("part.lead", { use: <code>use</code> })}</p>
    <section aria-label={t("part.list.label")}>
      <label className="feature-toggle"><input type="checkbox" checked={showHidden} onChange={e => setShowHidden(e.target.checked)} /> {t("part.showHidden")}</label>
      {error && <p role="alert">{error}</p>}
      {!parts && !error && <p role="status">{t("shell.loading")}</p>}
      {parts && rows.length === 0 && <p>{t("part.empty")}</p>}
      {rows.length > 0 && <div className="asset-scroll"><table className="feature-list part-list">
        <thead><tr><th>{t("strat.name")}</th><th>{t("strat.description")}</th><th>{t("part.col.exports")}</th><th>{t("part.col.version")}</th></tr></thead>
        <tbody>{rows.map(v => {
          const part = parts!.find(p => p.part_id === v.part_id)!;
          const latest = latestShown(part)?.version;
          return <tr key={`${v.part_id}/${v.version}`}>
            <td><Link href={`/parts/${encodeURIComponent(v.part_id)}/${v.version}`}>{v.name}</Link>{v.hidden && <small>{t("part.hiddenMark")}</small>}</td>
            <td><ListDescription text={v.description} /></td>
            <td><ExportList exports={v.exports} /></td>
            <td>{t("part.ver", { n: v.version })}{v.version === latest ? <small>{t("part.latest")}</small> : latest ? <small>{t("part.latestIs", { n: latest })}</small> : null}</td>
          </tr>;
        })}</tbody>
      </table></div>}
    </section>
  </div>;
}

function PartDetail({ partId, version }: { partId: string; version: number }) {
  const t = useT();
  const { parts, error } = usePartList();
  const part = parts?.find(p => p.part_id === partId);
  const saved = part?.versions.find(v => v.version === version);
  const [confirming, setConfirming] = useState(false);
  const [hideError, setHideError] = useState("");
  const opener = useRef<HTMLElement | null>(null);
  if (error) return <p role="alert">{error}</p>;
  if (!parts) return <p role="status">{t("shell.loading")}</p>;
  if (!part || !saved) return <section className="state"><h1>{t("strat.notFound.title")}</h1><p>{t("part.notFound.body")}</p><Link href="/parts">{t("strat.backList")}</Link></section>;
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
    <p><Link href="/parts">{t("strat.backListArrow")}</Link></p>
    <div className="section-heading">
      <h1>{saved.name}</h1>
      <div className="feature-actions">
        <button type="button" onClick={() => navigate(`/parts/${encodeURIComponent(partId)}/${version}/edit`)}>{t("strat.edit")}</button>
        {!saved.hidden && <button type="button" className="secondary" onClick={e => { opener.current = e.currentTarget; setConfirming(true); }}>{t("part.hide")}</button>}
      </div>
    </div>
    <section aria-label={t("part.def.label")}>
      <label>{t("part.version.label")}<select aria-label={t("part.version.label")} value={version} onChange={e => navigate(`/parts/${encodeURIComponent(partId)}/${e.target.value}`)}>
        {[...part.versions].reverse().map(v => <option key={v.version} value={v.version}>{t("part.verOption", { n: v.version, at: jst(v.saved_at) })}{v.hidden ? t("part.hiddenOpt") : ""}</option>)}
      </select></label>
      {saved.hidden && <p className="muted">{tn("part.hidden.note", { use: <code>use</code> })}</p>}
      <dl className="feature-definition">
        <dt>{t("strat.description")}</dt><dd>{saved.description || "—"}</dd>
        <dt>{t("part.field.exports")}</dt><dd><ExportList exports={saved.exports} /></dd>
        <dt>{t("part.field.source")}</dt><dd><pre className="feature-source">{saved.source}</pre></dd>
      </dl>
      <section aria-label={t("part.call.title")}>
        <h2>{t("part.call.title")}</h2>
        <ul>
          {!saved.hidden && latest === version && <li>{tn("part.call.latest", { code: <code>{useExample(saved, false)}</code> })}</li>}
          <li>{tn("part.call.pinned", { code: <code>{useExample(saved, true)}</code> })}</li>
        </ul>
        <p className="muted">{tn("part.call.after", { code: <code>p.{saved.exports[0]?.name ?? t("part.call.nameFallback")}</code> })}</p>
        <details className="strategy-field-note"><summary>{t("setup.note")}</summary>
          <p className="muted">{tn("part.call.how1", { pair: <code>{t("part.call.pair")}</code> })}</p>
          <p className="muted">{t("part.call.how2")}</p>
        </details>
      </section>
    </section>
    {confirming && <Modal title={t("part.hide.title", { name: saved.name })} close={() => setConfirming(false)} opener={opener.current}>
      <p>{t("part.hide.body", { name: saved.name, n: version })}</p>
      <details className="strategy-field-note"><summary>{t("setup.note")}</summary><p className="muted">{tn("part.hide.note", { pinned: <code>@{version}</code> })}</p></details>
      {hideError && <p role="alert">{hideError}</p>}
      <div className="feature-actions">
        <button type="button" className="secondary" onClick={() => setConfirming(false)}>{t("strat.cancel")}</button>
        <button type="button" onClick={() => void hide()}>{t("part.hide")}</button>
      </div>
    </Modal>}
  </div>;
}

function PartEditor({ base }: { base?: { partId: string; version: number } }) {
  const t = useT();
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
  if (base && parts && !saved) return <section className="state"><h1>{t("strat.notFound.title")}</h1><p>{t("part.notFound.body")}</p><Link href="/parts">{t("strat.backList")}</Link></section>;
  if (source === undefined) return <p role="status">{t("shell.loading")}</p>;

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
    <p><Link href={back}>{base ? t("part.back.detail") : t("strat.backListArrow")}</Link></p>
    <h1>{base ? t("part.edit.title", { name: saved?.name ?? "" }) : t("part.add.title")}</h1>
    <p className="muted">{base ? t("part.edit.lead", { n: base.version }) : t("part.add.lead")}</p>
    <div className="feature-workbench">
      <section className="feature-editor" aria-label={t("part.field.source")}>
        <h2>{t("part.field.source")}</h2>
        <DslEditor label={t("part.editor.script")} value={source} onChange={setSource} help={help} diagnostics={analysis?.diagnostics ?? []} onCursor={setCaret} rows={10} />
        <details className="strategy-field-note"><summary>{t("part.howto.summary")}</summary>
          <p className="muted">{tn("part.howto.body", { p: <code>{t("part.code.param")}</code>, i: <code>{t("part.code.input")}</code>, v: <code>{t("part.code.var")}</code>, e: <code>{t("part.code.export")}</code>, c: <code>@comment</code>,
            kw: ["entry", "exit", "import", "snapshot", "track", "chart", "universe", "use"].flatMap((w, k) => [...(k ? [t("part.sep")] : []), <code key={w}>{w}</code>]) })}</p>
        </details>
        {current?.error && <p role="alert">{current.error}</p>}
        <div aria-live="polite" className="feature-analysis">
          {!analysis && !current?.error && <p role="status" className="muted">{t("part.analyzing")}</p>}
          {analysis && <><p>{t("part.exports.label")}</p><ExportList exports={analysis.exports} />
            {analysis.exports.length === 0 && analysis.diagnostics.length === 0 && <p className="muted">{tn("part.exports.none", { code: <code>{t("part.code.exportOne")}</code> })}</p>}</>}
        </div>
        <section className="feature-save-fields" aria-label={t("part.save.label")}>
          <h3>{t("part.save.label")}</h3>
          <label>{t("strat.name")}<input aria-label={t("strat.name")} value={name} readOnly={Boolean(base)} onChange={e => setName(e.target.value)} /></label>
          <p className="muted">{base ? t("part.name.fixed") : t("part.name.new")}</p>
          {!base && name.trim() !== "" && !nameOk && <p role="alert">{t("part.name.bad")}</p>}
          <label>{t("strat.description")}<textarea aria-label={t("strat.description")} value={description} onChange={e => setDescription(e.target.value)} /></label>
          <button type="button" disabled={!canSave} onClick={e => { opener.current = e.currentTarget; setConfirmed(false); setSaveError(""); setConfirming(true); }}>{t("part.save.review")}</button>
          {!canSave && analysis && analysis.diagnostics.length === 0 && !nameOk && <p className="muted">{t("part.save.needName")}</p>}
        </section>
      </section>
      <FeatureHelp help={help} focus={functionAt(source, caret, help)} onInsert={insert} />
    </div>
    {confirming && <Modal title={t("part.confirm.title")} close={() => setConfirming(false)} opener={opener.current}>
      <dl className="feature-definition">
        <dt>{t("strat.name")}</dt><dd>{name.trim()}</dd>
        <dt>{t("strat.description")}</dt><dd>{description.trim() || "—"}</dd>
        <dt>{t("part.field.exports")}</dt><dd><ExportList exports={analysis?.exports ?? []} /></dd>
        <dt>{t("part.field.source")}</dt><dd><pre className="feature-source">{source}</pre></dd>
      </dl>
      <p className="muted">{base ? t("part.confirm.keep", { n: base.version }) : t("part.confirm.first")}</p>
      <label><input type="checkbox" checked={confirmed} onChange={e => setConfirmed(e.target.checked)} /> {t("part.confirm.check")}</label>
      {saveError && <p role="alert">{saveError}</p>}
      <div className="feature-actions">
        <button type="button" className="secondary" onClick={() => setConfirming(false)}>{t("strat.cancel")}</button>
        <button type="button" disabled={!confirmed || busy} onClick={() => void save()}>{t("part.confirm.submit")}</button>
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
