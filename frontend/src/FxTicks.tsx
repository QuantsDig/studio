import { useEffect, useState } from "react";
import { ApiError, fxFollowApi, fxTicksApi, fxViewApi, jst, type FxTickCapture } from "./api";
import { keyOf, plural, t as say, useT, type MessageKey } from "./i18n";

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
export const WHY: Record<string, MessageKey> = {
  UNTIL: keyOf("tick.why.until"), FULL: keyOf("tick.why.full"), STOPPED: keyOf("tick.why.stopped"),
  WRITE_FAILED: keyOf("tick.why.writeFailed"), BEHIND: keyOf("tick.why.behind"),
};

/** The state in one line: going, ended (and why), or never started. */
export function stateText(c: FxTickCapture): string {
  return captureText(c, (c.pairs ?? []).map(pairText).join(say("fol.sep")));
}

/** The words of a capture's state for the pairs or symbols already written (the crypto's trades say the same). */
export function captureText(c: FxTickCapture, pairs: string): string {
  if (c.capturing) return say("tick.state.going", { pairs, since: at(c.started) });
  if (c.started !== null) return say("tick.state.stopped", { why: WHY[c.stopped ?? ""] ? say(WHY[c.stopped ?? ""]) : c.stopped ?? "—", at: at(c.stopped_at), pairs, since: at(c.started) });
  return say("tick.state.never");
}

/**
 * データ設定「ティックの書き留め」(qql.md 2.9f; the user's permission 2026-12-05 (14 days, 3 pairs), and 2026-12-15 a rolling
 * year as the crypto trades', 「揃える」): a few pairs' rates written down until the person stops it, to read how far a rate moves in
 * the time an order takes. The days older than 183 (about half a year, 2026-12-18) (and the oldest over the most bytes) are deleted day by day. Started and
 * stopped by the person at this machine's screen only.
 */
export default function FxTicksPanel() {
  const t = useT();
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
  return <section className="setup-basics" id="setup-fx-ticks" aria-label={t("tick.label")}>
    <div>
      <span>{t("tick.title", { most })}{state === "ready" && capture && <strong>{capture.capturing ? plural((capture.pairs ?? []).length, { one: t("tick.pairs.one", { n: (capture.pairs ?? []).length }), other: t("tick.pairs.other", { n: (capture.pairs ?? []).length }) }) : t("tick.stoppedNow")}</strong>}</span>
      {state === "loading" && <small className="muted">{t("setup.loading")}</small>}
      {state === "lan" && <small className="muted">{t("fol.lan")}</small>}
      {state === "off" && <small className="muted">{t("tick.off")}</small>}
      {state === "error" && <p role="alert">{t("fol.readFail", { error })}</p>}
      {state === "ready" && capture && <>
        <small>{stateText(capture)}</small>
        <small className="muted" title={`${capture.bytes.toLocaleString()} bytes`}>{t("tick.size", { size: sizeText(capture.bytes), max: sizeText(capture.max_bytes), days: capture.max_days })}</small>
        {capture.pruned && <small className="muted">{t("tick.pruned", { files: capture.pruned.files, size: sizeText(capture.pruned.bytes), at: at(capture.pruned.at) })}</small>}
        <small className="muted">{t("tick.about", { days: capture.max_days })}</small>
      </>}
      {draft && capture && <div className="fx-follow-edit">
        <fieldset><legend>{t("tick.legend", { most })}</legend>
          {(choices.length ? choices : FIRST).map(pair => { const on = draft.pairs.includes(pair); return <label key={pair}><input type="checkbox" checked={on} disabled={!on && draft.pairs.length >= most}
            onChange={e => setDraft({ ...draft, pairs: e.target.checked ? [...draft.pairs, pair] : draft.pairs.filter(x => x !== pair) })} /> {pairText(pair)}</label>; })}
        </fieldset>
      </div>}
      {state === "ready" && error && <p role="alert">{error}</p>}
    </div>
    {state === "ready" && capture && <div className="setup-actions">
      {capture.capturing ? <button className="secondary" disabled={saving} onClick={() => void act(fxTicksApi.stop)}>{t("tick.stop")}</button>
        : !draft ? <button className="secondary" onClick={begin}>{t("tick.start")}</button>
        : <><button className="secondary" onClick={() => setDraft(undefined)}>{t("fol.cancel")}</button>
          <button disabled={saving || draft.pairs.length === 0} onClick={() => void act(() => fxTicksApi.start(draft.pairs))}>{draft.pairs.length ? t("tick.write", { pairs: draft.pairs.map(pairText).join(t("fol.sep")) }) : t("tick.choose")}</button></>}
    </div>}
  </section>;
}
