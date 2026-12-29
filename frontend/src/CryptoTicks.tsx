import { useEffect, useState } from "react";
import { ApiError, cryptoTicksApi, jst, type CryptoTickCapture } from "./api";
import { sizeText } from "./FxTicks";

const symbolText = (symbol: string) => symbol.replace("_", "/");
const at = (ms: number | null) => typeof ms === "number" ? jst(new Date(ms).toISOString()) : "—";
const WHY: Record<string, string> = {
  FULL: "今日の分だけで上限に届きました", STOPPED: "止めました",
  WRITE_FAILED: "ファイルに書けず止めました（原因を除けば、また始められます）", BEHIND: "書き込みが追いつかず止めました",
};

/** The state in one line: going (since when), ended (and why), or never started. */
export function cryptoStateText(c: CryptoTickCapture): string {
  const symbols = (c.pairs ?? []).map(symbolText).join("・");
  if (c.capturing) return `書き留めています: ${symbols}・${at(c.started)} から`;
  if (c.started !== null) return `止まっています（${WHY[c.stopped ?? ""] ?? c.stopped ?? "—"}・${at(c.stopped_at)}）。前の回: ${symbols}・${at(c.started)} から`;
  return "書き留めていません";
}

/**
 * データ設定「暗号資産の約定」(qql.md 2.9h; the user's decisions 2026-12-15 and a rolling year): every trade of
 * the crypto symbols written down, the days older than a year (and over the most bytes) deleted day by day. Started and stopped by
 * the person at this machine's screen only. Counts and delays are shown, never a price.
 */
export default function CryptoTicksPanel() {
  const [capture, setCapture] = useState<CryptoTickCapture>();
  const [state, setState] = useState<"loading" | "lan" | "off" | "error" | "ready">("loading");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    const ask = new AbortController();
    cryptoTicksApi.read(ask.signal).then(c => {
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
  const act = async (step: () => Promise<CryptoTickCapture>) => {
    setSaving(true); setError("");
    try { setCapture(await step()); } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally { setSaving(false); }
  };
  const seen = Object.entries(capture?.since_start?.symbols ?? {});
  return <section className="setup-basics" id="setup-crypto-ticks" aria-label="暗号資産の市場の取引履歴">
    <div>
      <span>暗号資産の市場の取引履歴（ティックの書き留め・任意） {state === "ready" && capture && <strong>{capture.capturing ? "書き留めています" : "止めています"}</strong>}</span>
      {state === "loading" && <small className="muted">読込中…</small>}
      {state === "lan" && <small className="muted">この設定は、自宅LANの端末からは見られません（この機械の画面か、Tailscale 経由で開いた画面で見て変えられます）。</small>}
      {state === "off" && <small className="muted">この起動の Service には、暗号資産の市場の取引履歴の書き留めがありません。</small>}
      {state === "error" && <p role="alert">読めませんでした: {error}</p>}
      {state === "ready" && capture && <>
        <small>{cryptoStateText(capture)}</small>
        <small className="muted" title={`${capture.bytes.toLocaleString()} bytes`}>ファイルの合計: {sizeText(capture.bytes)} / 上限 {sizeText(capture.max_bytes)}・{capture.max_days}日分を残します</small>
        {capture.pruned && <small className="muted">古い日を消しました: {capture.pruned.files}ファイル・{sizeText(capture.pruned.bytes)}（{at(capture.pruned.at)}）</small>}
        {seen.length > 0 && <small className="muted">この起動から届いた市場の取引: {seen.map(([symbol, s]) => `${symbolText(symbol)} ${s.trades.toLocaleString()}件（遅れ 平均 ${s.delay_mean_ms ?? "—"}ms・最大 ${s.delay_max_ms}ms）`).join("、")}</small>}
        <small className="muted">GMOコインの市場の取引履歴（全員の取引。BTC・ETH・XRP）を1件ずつ書き留めます。あなた自身の約定ではありません。気配（BID・ASK）は書きません。止めるまで続け、日付が変わるたびに{capture.max_days}日より古い日と、上限を超えた分の古い日のファイルを消します。注文は出しません。初めは止まっています。</small>
      </>}
      {state === "ready" && error && <p role="alert">{error}</p>}
    </div>
    {state === "ready" && capture && <div className="setup-actions">
      {capture.capturing ? <button className="secondary" disabled={saving} onClick={() => void act(cryptoTicksApi.stop)}>書き留めを止める</button>
        : <button disabled={saving} onClick={() => void act(cryptoTicksApi.start)}>BTC・ETH・XRP の市場の取引履歴を書き留める</button>}
    </div>}
  </section>;
}
