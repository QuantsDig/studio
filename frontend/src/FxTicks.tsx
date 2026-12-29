import { useEffect, useState } from "react";
import { ApiError, fxFollowApi, fxTicksApi, fxViewApi, jst, type FxTickCapture } from "./api";

/** The pairs offered first (the Service's own when none are named). */
const FIRST = ["USD_JPY", "EUR_JPY", "GBP_JPY"];
const pairText = (pair: string) => pair.replace("_", "/");
const at = (ms: number | null) => typeof ms === "number" ? jst(new Date(ms).toISOString()) : "—";
/** Bytes said in MB (one decimal under 10 MB) or GB (one decimal from 1 GB), the exact count kept in the title. */
export function sizeText(bytes: number): string {
  const mb = bytes / 1_000_000;
  if (mb >= 1_000) return `${(mb / 1_000).toFixed(1)} GB`;
  return mb < 10 ? `${mb.toFixed(1)} MB` : `${Math.round(mb).toLocaleString()} MB`;
}
const WHY: Record<string, string> = {
  UNTIL: "決めた日数を過ぎました", FULL: "今日の分だけで上限に届きました", STOPPED: "止めました",
  WRITE_FAILED: "ファイルに書けず止めました（原因を除けば、また始められます）", BEHIND: "書き込みが追いつかず止めました",
};

/** The state in one line: going, ended (and why), or never started. */
export function stateText(c: FxTickCapture): string {
  const pairs = (c.pairs ?? []).map(pairText).join("・");
  if (c.capturing) return `書き留めています: ${pairs}・${at(c.started)} から`;
  if (c.started !== null) return `止まっています（${WHY[c.stopped ?? ""] ?? c.stopped ?? "—"}・${at(c.stopped_at)}）。前の回: ${pairs}・${at(c.started)} から`;
  return "書き留めていません";
}

/**
 * データ設定「ティックの書き留め」(qql.md 2.9f; the user's permission 2026-12-05 (14 days, 3 pairs), and 2026-12-15 a rolling
 * year as the crypto trades', 「揃える」): a few pairs' rates written down until the person stops it, to read how far a rate moves in
 * the time an order takes. The days older than 183 (about half a year, 2026-12-18) (and the oldest over the most bytes) are deleted day by day. Started and
 * stopped by the person at this machine's screen only.
 */
export default function FxTicksPanel() {
  const [capture, setCapture] = useState<FxTickCapture>();
  const [state, setState] = useState<"loading" | "lan" | "off" | "error" | "ready">("loading");
  const [error, setError] = useState("");
  const [choices, setChoices] = useState<string[]>([]);
  const [draft, setDraft] = useState<{ pairs: string[] }>();
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    const ask = new AbortController();
    fxTicksApi.read(ask.signal).then(c => {
      if (typeof c?.capturing !== "boolean") { setState("off"); return; }
      setCapture(c); setState("ready");
    }, e => {
      if (ask.signal.aborted) return;
      if (e instanceof ApiError && e.status === 403) setState("lan");
      else if (e instanceof ApiError && e.status === 404) setState("off");
      else { setState("error"); setError(e instanceof Error ? e.message : String(e)); }
    });
    return () => ask.abort();
  }, []);
  const begin = () => {
    if (!capture) return;
    setError("");
    setDraft({ pairs: capture.pairs?.length ? capture.pairs : FIRST });
    // From the 対象ペア (the user, 12-06 13:25): the pairs whose bars are taken in; all pairs when none is chosen or it can't be read.
    if (choices.length === 0) fxFollowApi.read().then(f => f.pairs?.length ? setChoices(f.pairs.map(p => p.pair)) : Promise.reject(), () => fxViewApi.pairs().then(r => setChoices(r.pairs.filter(p => !p.synthetic).map(p => p.pair))))
      .catch(() => setChoices(FIRST));
  };
  const act = async (step: () => Promise<FxTickCapture>) => {
    setSaving(true); setError("");
    try { setCapture(await step()); setDraft(undefined); } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally { setSaving(false); }
  };
  const most = capture?.max_pairs ?? 3;
  return <section className="setup-basics" id="setup-fx-ticks" aria-label="遅れの計測">
    <div>
      <span>遅れの計測（ティックの書き留め・任意・{most}ペアまで） {state === "ready" && capture && <strong>{capture.capturing ? `${(capture.pairs ?? []).length}ペア` : "止めています"}</strong>}</span>
      {state === "loading" && <small className="muted">読込中…</small>}
      {state === "lan" && <small className="muted">この設定は、自宅LANの端末からは見られません（この機械の画面か、Tailscale 経由で開いた画面で見て変えられます）。</small>}
      {state === "off" && <small className="muted">この起動の Service には、ティックの書き留めがありません。</small>}
      {state === "error" && <p role="alert">読めませんでした: {error}</p>}
      {state === "ready" && capture && <>
        <small>{stateText(capture)}</small>
        <small className="muted" title={`${capture.bytes.toLocaleString()} bytes`}>ファイルの合計: {sizeText(capture.bytes)} / 上限 {sizeText(capture.max_bytes)}・{capture.max_days}日分を残します</small>
        {capture.pruned && <small className="muted">古い日を消しました: {capture.pruned.files}ファイル・{sizeText(capture.pruned.bytes)}（{at(capture.pruned.at)}）</small>}
        <small className="muted">選んだペアの BID・ASK が変わるたびに（変わらなくても10秒ごとに）書き留め、「見てから注文が届くまでに値がどれだけ動くか」（注文が何秒遅れると、値がどれだけ不利に動くか）を測ります。注文は出しません。初めは止まっています。止めるまで続け、日付（UTC）が変わるたびに {capture.max_days}日より古い日のファイルと、上限を超えた分を古い日から消します。</small>
      </>}
      {draft && capture && <div className="fx-follow-edit">
        <fieldset><legend>ペア（{most}つまで）</legend>
          {(choices.length ? choices : FIRST).map(pair => { const on = draft.pairs.includes(pair); return <label key={pair}><input type="checkbox" checked={on} disabled={!on && draft.pairs.length >= most}
            onChange={e => setDraft({ ...draft, pairs: e.target.checked ? [...draft.pairs, pair] : draft.pairs.filter(x => x !== pair) })} /> {pairText(pair)}</label>; })}
        </fieldset>
      </div>}
      {state === "ready" && error && <p role="alert">{error}</p>}
    </div>
    {state === "ready" && capture && <div className="setup-actions">
      {capture.capturing ? <button className="secondary" disabled={saving} onClick={() => void act(fxTicksApi.stop)}>書き留めを止める</button>
        : !draft ? <button className="secondary" onClick={begin}>始める…</button>
        : <><button className="secondary" onClick={() => setDraft(undefined)}>やめる</button>
          <button disabled={saving || draft.pairs.length === 0} onClick={() => void act(() => fxTicksApi.start(draft.pairs))}>{draft.pairs.length ? `${draft.pairs.map(pairText).join("・")} を書き留める` : "ペアを選んでください"}</button></>}
    </div>}
  </section>;
}
