import { FEATURE_CHECK } from "./screenWords";
import { ParameterName } from "./ParameterName";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  ApiError, featureApi,
  type Analysis, type Evidence, type ParamValue, type PreviewContext, type PreviewRequest,
  type PreviewResult, type PreviewSource, type Target,
} from "./api";
import { FeatureChart } from "./FeatureChart";
import { errorGuidance, formatValue, reasonLabel, scopeLabel } from "./featureLabels";
import { Link } from "./nav";
import { instrumentCode } from "./strategyLabels";

/** How many output days the Preview shows by default (about one year). */
const DEFAULT_DAYS = 250;
const DEBOUNCE_MS = 300;
/** The instrument list shows at most this many matches; the search narrows the rest. */
const LISTED_INSTRUMENTS = 200;

function instrumentMatches(i: { instrument_id: string; code: string | null; name: string | null }, needle: string) {
  return i.instrument_id.toLowerCase().includes(needle) || (i.code ?? "").toLowerCase().includes(needle) || (i.name ?? "").toLowerCase().includes(needle);
}

type Failure = { message: string; code?: string };
type Shown = { key: string; result?: PreviewResult; failure?: Failure };
type Detail = { key: string; data?: Evidence; failure?: Failure };

function failureOf(error: unknown): Failure {
  return error instanceof ApiError ? { message: error.message, code: error.code } : { message: String(error) };
}

function FailureMessage({ failure, prefix }: { failure: Failure; prefix: string }) {
  const guidance = errorGuidance(failure.code);
  return <div role="alert">
    <p>{prefix}{guidance ?? failure.message}</p>
    {guidance && <details><summary>詳しいエラー</summary>{failure.message}</details>}
  </div>;
}

/**
 * The Preview of one source (entered or saved): target, period and parameters, the graph,
 * the output range and the selected day's detail. Only the current conditions' request and
 * result are kept; a change discards them, and a late answer to older conditions is
 * dropped. Nothing is cached or saved.
 */
export function FeaturePreview({ source, analysis, context }: {
  source: PreviewSource | undefined;
  analysis: Analysis | undefined;
  context: PreviewContext | undefined;
}) {
  const output = analysis?.output ?? undefined;
  const scope = output?.scope;
  const sessions = context?.sessions ?? [];
  const [instrument, setInstrument] = useState<string>();
  const [instrumentQuery, setInstrumentQuery] = useState("");
  const [group, setGroup] = useState<string>();
  const [range, setRange] = useState<{ from: string; to: string }>();
  const [values, setValues] = useState<Record<string, string>>({});
  const [shown, setShown] = useState<Shown>();
  const [detailOpen, setDetailOpen] = useState(false);
  const [detailDay, setDetailDay] = useState<string>();
  const [detail, setDetail] = useState<Detail>();
  const chosenInstrument = useRef(false);

  // The initial instrument; one the user chose is never replaced.
  useEffect(() => {
    if (!chosenInstrument.current && context) setInstrument(context.default_instrument ?? context.instruments[0]?.instrument_id);
  }, [context]);
  useEffect(() => { if (!group && context?.groups.length) setGroup(context.groups[0].key); }, [context, group]);

  // The default period: the last DEFAULT_DAYS sessions that the warm-up leaves computable.
  const warmup = analysis?.warmup_observations ?? 0;
  const defaultRange = useMemo(() => {
    if (!sessions.length) return undefined;
    const start = Math.min(sessions.length - 1, Math.max(warmup, sessions.length - DEFAULT_DAYS));
    return { from: sessions[start], to: sessions[sessions.length - 1] };
  }, [sessions, warmup]);
  const period = range ?? defaultRange;

  const parameters = analysis?.parameters ?? [];
  const parameterValues: Record<string, ParamValue> | undefined = useMemo(() => {
    const out: Record<string, ParamValue> = {};
    for (const p of parameters) {
      const text = values[p.name];
      if (text === undefined || text === "") { out[p.name] = p.default; continue; }
      if (p.kind === "Bool") { out[p.name] = text === "true"; continue; }
      const n = Number(text);
      if (!Number.isFinite(n) || (p.kind === "Int" && !Number.isInteger(n))) return undefined;
      out[p.name] = n;
    }
    return out;
  }, [parameters, values]);

  const target: Target | undefined = scope === "Market" ? { kind: "market" }
    : scope === "Group" ? (group ? { kind: "group", id: group } : undefined)
    : scope === "Instrument" && instrument ? { kind: "instrument", id: instrument } : undefined;

  const request: PreviewRequest | undefined = source && analysis && !analysis.diagnostics.length && target && period && parameterValues
    ? { ...source, parameters: parameterValues, from: period.from, to: period.to, target }
    : undefined;
  const key = request ? JSON.stringify(request) : "";

  useEffect(() => {
    // A change of conditions discards the previous result at once.
    setShown(key ? { key } : undefined);
    if (!request) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      featureApi.preview(request, controller.signal)
        .then(result => { if (!controller.signal.aborted) setShown({ key, result }); })
        .catch(error => { if (!controller.signal.aborted) setShown({ key, failure: failureOf(error) }); });
    }, DEBOUNCE_MS);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [key]);

  const result = shown?.key === key ? shown.result : undefined;
  const failure = shown?.key === key ? shown.failure : undefined;

  // The selected day's detail belongs to one day under the current conditions.
  useEffect(() => { setDetailOpen(false); setDetailDay(undefined); setDetail(undefined); }, [key]);
  const day = detailDay ?? result?.points.at(-1)?.day;
  useEffect(() => {
    setDetail(undefined);
    if (!detailOpen || !request || !result || !day) return;
    const detailKey = `${key}|${day}`;
    const controller = new AbortController();
    setDetail({ key: detailKey });
    featureApi.evidence({ ...request, day }, controller.signal)
      .then(data => { if (!controller.signal.aborted) setDetail({ key: detailKey, data }); })
      .catch(error => { if (!controller.signal.aborted) setDetail({ key: detailKey, failure: failureOf(error) }); });
    return () => controller.abort();
  }, [detailOpen, day, key, result]);

  if (!context) return <section className="feature-preview" aria-label={FEATURE_CHECK} id="feature-preview" tabIndex={-1}><h2>{FEATURE_CHECK}</h2><p role="status">データを読み込んでいます…</p></section>;
  if (!sessions.length) return <section className="feature-preview" aria-label={FEATURE_CHECK} id="feature-preview" tabIndex={-1}><h2>{FEATURE_CHECK}</h2>
    <p role="status">取得済みの日足がありません。<Link href="/setup">データ設定</Link>で取得してください。</p></section>;

  const instrumentName = (id: string) => {
    const found = context.instruments.find(i => i.instrument_id === id);
    return found?.name ? `${instrumentCode(id)} ${found.name}` : instrumentCode(id);
  };
  // The whole list is thousands of instruments; the search narrows it by code or name, and the
  // selected instrument stays listed so the shown value never silently changes.
  const needle = instrumentQuery.trim().toLowerCase();
  const matching = needle ? context.instruments.filter(i => instrumentMatches(i, needle)) : context.instruments;
  const listed = matching.slice(0, LISTED_INSTRUMENTS);
  if (instrument && !listed.some(i => i.instrument_id === instrument)) {
    const chosen = context.instruments.find(i => i.instrument_id === instrument);
    if (chosen) listed.unshift(chosen);
  }
  const kind = output?.kind ?? "number";
  const counted = result?.points.some(p => p.admitted !== null) ?? false;

  return <section className="feature-preview" aria-label={FEATURE_CHECK} id="feature-preview" tabIndex={-1}>
    <h2>{FEATURE_CHECK}</h2>
    <div className="feature-preview-controls">
      {scope === "Instrument" && <>
        <label>銘柄を探す
          <input type="search" aria-label="銘柄を探す" placeholder="コードか名前（例 7203、トヨタ）" value={instrumentQuery} onChange={e => {
            const query = e.target.value;
            setInstrumentQuery(query);
            // Keep the shown instrument if it still matches; otherwise move to the first match.
            const wanted = query.trim().toLowerCase();
            const first = wanted ? context.instruments.find(i => instrumentMatches(i, wanted)) : undefined;
            const current = context.instruments.find(i => i.instrument_id === instrument);
            if (first && !(current && instrumentMatches(current, wanted))) { chosenInstrument.current = true; setInstrument(first.instrument_id); }
          }} />
        </label>
        <label>銘柄
          <select aria-label="銘柄" value={instrument ?? ""} onChange={e => { chosenInstrument.current = true; setInstrument(e.target.value); }}>
            {listed.map(i => <option key={i.instrument_id} value={i.instrument_id}>{instrumentName(i.instrument_id)}</option>)}
          </select>
          {matching.length > listed.length && <small className="muted">{matching.length.toLocaleString()}件のうち先頭{listed.length}件を表示しています。さらに絞り込んでください。</small>}
          {!matching.length && <small className="muted">一致する銘柄がありません。</small>}
        </label>
      </>}
      {scope === "Group" && <label>業種キー
        <select aria-label="業種キー" value={group ?? ""} onChange={e => setGroup(e.target.value)}>
          {context.groups.map(g => <option key={g.key} value={g.key}>{g.key}{g.name ? ` ${g.name}` : ""}</option>)}
        </select>
      </label>}
      {scope === "Market" && <p>対象: 市場（日ごとの観測母集団の集計）</p>}
      <label>開始日<input type="date" aria-label="開始日" value={period?.from ?? ""} min={sessions[0]} max={sessions.at(-1)}
        onChange={e => period && setRange({ ...period, from: e.target.value })} /></label>
      <label>終了日<input type="date" aria-label="終了日" value={period?.to ?? ""} min={sessions[0]} max={sessions.at(-1)}
        onChange={e => period && setRange({ ...period, to: e.target.value })} /></label>
      {parameters.map(p => <label key={p.name}><ParameterName p={p} />
        {p.kind === "Bool"
          ? <select aria-label={`$${p.name}`} value={values[p.name] ?? String(p.default)} onChange={e => { const value = e.target.value; setValues(v => ({ ...v, [p.name]: value })); }}>
              <option value="true">はい（true）</option><option value="false">いいえ（false）</option>
            </select>
          : <input aria-label={`$${p.name}`} inputMode="decimal" value={values[p.name] ?? String(p.default)} onChange={e => { const value = e.target.value; setValues(v => ({ ...v, [p.name]: value })); }} />}
      </label>)}
    </div>
    {parameterValues === undefined && <p role="alert">parameterの値を確認してください（Intは整数、Numberは数値）。</p>}
    {!source && <p role="status">計算式を修正すると、{FEATURE_CHECK}を表示します。</p>}
    {source && analysis?.diagnostics.length === 0 && request && !result && !failure && <p role="status">分析指標を計算しています…</p>}
    {failure && <FailureMessage failure={failure} prefix={`${FEATURE_CHECK}を計算できません: `} />}
    {result && <>
      <p className="muted" aria-label="出力範囲">
        {scopeLabel(result.output.scope)}の値 · 出力範囲 <span className="nowrap">{result.range_hint.first_output_day ?? "—"}〜{result.points.at(-1)?.day ?? "—"}</span>
        {" "}· 暖機 {result.range_hint.warmup_observations}観測（表示開始より前に読んだ観測）
      </p>
      <FeatureChart
        points={result.points}
        sourceClose={result.source_close}
        kind={kind}
        unit={result.output.unit}
        selectedDay={detailOpen ? day : undefined}
        onSelectDay={d => { setDetailDay(d); setDetailOpen(true); }}
      />
      {result.output.scope !== "Instrument" && <details className="feature-detail" open={detailOpen} onToggle={e => setDetailOpen(e.currentTarget.open)}>
        <summary>当日観測された対象を確認</summary>
        {detailOpen && <>
          <label>選択日<select aria-label="選択日" value={day ?? ""} onChange={e => setDetailDay(e.target.value)}>
            {result.points.map(p => <option key={p.day} value={p.day}>{p.day}</option>)}
          </select></label>
          {detail?.key === `${key}|${day}` && detail.data
            ? <div aria-label="選択日の詳細">
                <p>{detail.data.day}: 値 {detail.data.reason ? reasonLabel(detail.data.reason) : formatValue(detail.data.value, kind)}
                  {detail.data.admitted !== null && <> · 採用 {detail.data.admitted}件 · 除外 {detail.data.excluded}件</>}
                  {" "}· member {detail.data.members.length}件</p>
                <ul className="feature-members">
                  {detail.data.members.map(m => <li key={m.instrument_id}>{instrumentName(m.instrument_id)}{m.group_key ? ` → ${m.group_key}` : ""}</li>)}
                </ul>
              </div>
            : detail?.failure ? <FailureMessage failure={detail.failure} prefix="選択日の詳細を取得できません: " />
            : <p role="status">選択日の詳細を取得しています…</p>}
        </>}
      </details>}
      <details>
        <summary>日ごとの値（{result.points.length}日）</summary>
        <div className="asset-scroll"><table aria-label="日ごとの値">
          <thead><tr><th>観測日</th><th>値</th>{counted && <><th>採用</th><th>除外</th></>}</tr></thead>
          <tbody>{result.points.map(p => <tr key={p.day}>
            <td>{p.day}</td>
            <td>{p.reason ? reasonLabel(p.reason) : formatValue(p.value, kind)}</td>
            {counted && <><td>{p.admitted ?? "—"}</td><td>{p.excluded ?? "—"}</td></>}
          </tr>)}</tbody>
        </table></div>
      </details>
    </>}
  </section>;
}
