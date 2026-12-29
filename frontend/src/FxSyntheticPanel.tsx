import { useState } from "react";
import { ApiError, fxSyntheticApi, type Snapshot } from "./api";
import { keyOf, t, useT } from "./i18n";
import { tn } from "./i18n/nodes";

/**
 * データ設定の「架空のペア DIG/JPY」(runtime.md 1.6.2, the user 2026-12-19 「合成データを仮想通貨ペアにする案…きりかえなくても
 * きょうぞんできるような。ベンチで使えますし」): the made-up pair beside the real ones, on or off at this machine's screen. Nothing
 * of the real pairs changes; its bars are kept apart and go at the next start after it is turned off.
 */
export default function FxSyntheticPanel({ snapshot, changed }: { snapshot: Snapshot; changed: () => Promise<void> | void }) {
  useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const state = snapshot.fx_synthetic;
  if (!state) return null;
  const name = state.shown_as;
  const turn = async (on: boolean) => {
    setBusy(true); setError("");
    try { await fxSyntheticApi.set(on); await changed(); }
    catch (e) {
      setError(e instanceof ApiError && e.code === "LAN_LOCAL_ONLY" ? t("fxsyn.errLan")
        : e instanceof ApiError && e.code === "DEMO_ACTIVE" ? t("fxsyn.errDemo")
        : e instanceof Error ? e.message : String(e));
    } finally { setBusy(false); }
  };
  return <section className="setup-basics" id="setup-fx-synthetic" aria-label={t("fxsyn.aria")}>
    <div>
      <span>{tn("fxsyn.line", { name, state: <strong>{t(state.on ? keyOf("fxsyn.on") : keyOf("fxsyn.off"))}</strong> })}</span>
      <small className="muted">{t("fxsyn.about", { name })}</small>
      {snapshot.demo && <small className="muted">{t("fxsyn.demoNote")}</small>}
      {error && <p role="alert">{error}</p>}
    </div>
    <button type="button" className={state.on ? "secondary" : undefined} disabled={busy || (snapshot.demo && !state.on)} onClick={() => void turn(!state.on)}>
      {busy ? t(state.on ? keyOf("fxsyn.removing") : keyOf("fxsyn.adding")) : t(state.on ? keyOf("fxsyn.remove") : keyOf("fxsyn.add"), { name })}
    </button>
  </section>;
}
