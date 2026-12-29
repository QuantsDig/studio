import { useEffect, useState } from "react";
import { ApiError, cryptoTicksApi, jst, type CryptoTickCapture } from "./api";
import { captureText, sizeText } from "./FxTicks";
import { num } from "./i18n/fmt";
import { t as say, useT } from "./i18n";

const symbolText = (symbol: string) => symbol.replace("_", "/");
const at = (ms: number | null) => typeof ms === "number" ? jst(new Date(ms).toISOString()) : "—";
/** The state in one line: going (since when), ended (and why), or never started. */
export function cryptoStateText(c: CryptoTickCapture): string {
  return captureText(c, (c.pairs ?? []).map(symbolText).join(say("fol.sep")));
}

/**
 * データ設定「暗号資産の約定」(qql.md 2.9h; the user's decisions 2026-12-15 and a rolling year): every trade of
 * the crypto symbols written down, the days older than a year (and over the most bytes) deleted day by day. Started and stopped by
 * the person at this machine's screen only. Counts and delays are shown, never a price.
 */
export default function CryptoTicksPanel() {
  const t = useT();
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
  return <section className="setup-basics" id="setup-crypto-ticks" aria-label={t("ctick.label")}>
    <div>
      <span>{t("ctick.title")}{state === "ready" && capture && <strong>{capture.capturing ? t("ctick.going") : t("tick.stoppedNow")}</strong>}</span>
      {state === "loading" && <small className="muted">{t("setup.loading")}</small>}
      {state === "lan" && <small className="muted">{t("fol.lan")}</small>}
      {state === "off" && <small className="muted">{t("ctick.off")}</small>}
      {state === "error" && <p role="alert">{t("fol.readFail", { error })}</p>}
      {state === "ready" && capture && <>
        <small>{cryptoStateText(capture)}</small>
        <small className="muted" title={`${capture.bytes.toLocaleString()} bytes`}>{t("tick.size", { size: sizeText(capture.bytes), max: sizeText(capture.max_bytes), days: capture.max_days })}</small>
        {capture.pruned && <small className="muted">{t("tick.pruned", { files: capture.pruned.files, size: sizeText(capture.pruned.bytes), at: at(capture.pruned.at) })}</small>}
        {seen.length > 0 && <small className="muted">{t("ctick.seen", { list: seen.map(([symbol, s]) => t("ctick.seen.item", { symbol: symbolText(symbol), n: num(s.trades), mean: s.delay_mean_ms ?? "—", max: s.delay_max_ms })).join(t("ctick.seen.sep")) })}</small>}
        <small className="muted">{t("ctick.about", { days: capture.max_days })}</small>
      </>}
      {state === "ready" && error && <p role="alert">{error}</p>}
    </div>
    {state === "ready" && capture && <div className="setup-actions">
      {capture.capturing ? <button className="secondary" disabled={saving} onClick={() => void act(cryptoTicksApi.stop)}>{t("tick.stop")}</button>
        : <button disabled={saving} onClick={() => void act(cryptoTicksApi.start)}>{t("ctick.start")}</button>}
    </div>}
  </section>;
}
