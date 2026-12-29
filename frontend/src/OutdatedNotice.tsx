import { useState } from "react";
import { ApiError, setupApi } from "./api";
import { Link } from "./nav";

/**
 * A Data Plane of the previous format (an update from an earlier build): every screen that reads the data is refused until it is
 * moved, and the data settings showed it as not fetched (2026-12-08: nothing said why the Japanese screens were gone).
 * The notice says so on every screen and moves it with one button (`POST /api/setup/upgrade`, the screen's `quantsdig upgrade-data-plane`):
 * nothing is fetched again and no key is needed; the view before stays until the next fetch publishes.
 */
export function OutdatedNotice({ moved }: { moved: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ message: string; fetch: boolean }>();
  const upgrade = () => {
    setBusy(true);
    setError(undefined);
    setupApi.upgrade().then(() => moved(), e => {
      const asks = e instanceof ApiError && e.code === "DATA_PLANE_UPGRADE_ASKS_SOURCES";
      setError({ message: e instanceof Error ? e.message : String(e), fetch: asks });
    }).finally(() => setBusy(false));
  };
  return <div className="demo-notice outdated-notice" role="alert">
    <p><strong>データが前の版の形式のままです。</strong>この版では読めないため、データを読む画面（日本株・為替のチャートや試算）が開けません。新しい形式に移すと、取得し直さずにそのまま使えます（すぐ終わり、APIキーも要りません）。</p>
    <p className="outdated-actions">
      <button type="button" onClick={upgrade} disabled={busy}>{busy ? "移しています…" : "新しい形式に移す"}</button>
      <span className="muted">ターミナルの <code>quantsdig upgrade-data-plane</code> と同じです。移す前の形式も次の取得まで残ります。</span>
    </p>
    {error && <p role="status">移せませんでした: {error.message}{error.fetch && <>（<Link href="/setup">データ設定</Link>で取得し直せます）</>}</p>}
  </div>;
}
