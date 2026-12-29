// The check for a new version and the announcements (docs/spec/runtime.md 1.9, 段A: told only; the person downloads and installs it).
// The Service reads two small public files once a day and keeps what they said; the screen of this machine shows it in three places:
// a small badge in the header when a newer version is out, one line above the page for an important announcement not read, and the
// section 「更新とお知らせ」 of the data settings. Elsewhere (the API answers 127.0.0.1 only) nothing is shown but a line in the settings.
import { useEffect, useState, useSyncExternalStore } from "react";
import { jst, updatesApi, type Updates } from "./api";
import { Link } from "./nav";
import { SHORT_NAME } from "./brand";
import { isPublicDemo } from "./publicDemo";
import { onThisMachine } from "./FxAutoMark";

/** The answer of /api/updates, shared by the three places; undefined until read, null when it cannot be read here. */
let known: Updates | null | undefined;
let asked = false;
const told = new Set<() => void>();
function keep(u: Updates | null) {
  // An answer not of this shape (an older Service without the API) is the same as none.
  known = u && typeof u.check === "boolean" && Array.isArray(u.announcements) ? u : null;
  told.forEach(f => f());
}
function load() {
  if (asked) return;
  // The public demo has no updates to tell (403, 旧番号 1583).
  if (isPublicDemo()) { keep(null); return; }
  asked = true;
  updatesApi.get().then(keep, () => keep(null));
}
function useUpdates(): [Updates | null | undefined, (u: Updates) => void] {
  useEffect(load, []);
  const u = useSyncExternalStore(f => { told.add(f); return () => { told.delete(f); }; }, () => known);
  return [u, keep];
}
/** For tests: forget what was read. */
export function forgetUpdates() { known = undefined; asked = false; }

/** The header's badge: only when a newer version is out (nothing when up to date, unknown or off). */
export function UpdateBadge() {
  const [u] = useUpdates();
  if (!u?.newer || !u.latest) return null;
  return <Link href="/setup#setup-update" className="update-badge"><span className="update-badge-long">新しい版 {u.latest.version}</span><span className="update-badge-short" aria-hidden="true">新しい版</span></Link>;
}

/** One line above the page: the newest important announcement not read here, with × to mark it read. */
export function ImportantNotice() {
  const [u, set] = useUpdates();
  const [error, setError] = useState("");
  const unread = (u?.announcements ?? []).filter(a => a.level === "important" && !a.read).sort((a, b) => b.date.localeCompare(a.date));
  const first = unread[0];
  if (!first) return null;
  const read = async () => {
    try { set(await updatesApi.read(first.id)); } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
  };
  return <p className="update-notice" role="status">
    <span>お知らせ（{first.date}）: {first.text.split("\n")[0]}</span>
    {" "}<Link href="/setup#setup-update">続きを読む{unread.length > 1 ? `（ほか ${unread.length - 1}件）` : ""}</Link>
    <button type="button" className="link-button update-notice-close" aria-label="このお知らせを閉じる" onClick={read}>×</button>
    {error && <small className="muted"> {error}</small>}
  </p>;
}

/** Why the last check read nothing, in a few words (the codes of runtime.md 1.9). */
export function whyText(code: string): string {
  if (code === "CONNECT") return "配る場所につながりませんでした";
  if (code === "BODY" || code === "NOT_JSON") return "配る場所のファイルを読めませんでした";
  if (code === "LATEST_MALFORMED") return "配る場所のファイルの版の形が違いました";
  if (code === "HTTP_404") return "配る場所にまだ版が置かれていません（配り始める前はこうなります。壊れてはいません）";
  if (code.startsWith("HTTP_")) return `配る場所が ${code.slice(5)} を返しました`;
  return code;
}

/** The section of the data settings: the versions, the last check, the switch, what is sent, and the announcements. */
export function UpdatesSection() {
  const [u, set] = useUpdates();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const act = async (step: () => Promise<Updates>) => {
    setBusy(true); setError("");
    try { set(await step()); } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    setBusy(false);
  };
  // `/setup#setup-update` (the badge, the notice) shows the section once it is drawn, also when the page is open already.
  const drawn = u !== undefined;
  useEffect(() => {
    if (!drawn) return;
    const go = () => { if (location.hash === "#setup-update") document.getElementById("setup-update")?.scrollIntoView(); };
    go();
    window.addEventListener("popstate", go);
    return () => window.removeEventListener("popstate", go);
  }, [drawn]);
  if (!u) {
    return <section className="setup-basics" id="setup-update" aria-label="更新とお知らせ">
      <div><span>更新とお知らせ</span>
        <small className="muted">{u === undefined ? "読んでいます…" : onThisMachine() ? "更新の確認の状態を読めませんでした。" : `新しい版とお知らせは、${SHORT_NAME} を動かしている機械の画面で見られます。`}</small></div>
    </section>;
  }
  const latest = u.latest;
  const status = !u.check ? "更新の確認はオフです。"
    : u.error ? `確かめられませんでした: ${whyText(u.error)}${u.checked_at ? `（${jst(u.checked_at)}）` : ""}。`
    : !u.checked_at || !latest ? "まだ確かめていません。"
    : u.newer ? `新しい版 ${latest.version} があります${latest.pub_date ? `（${latest.pub_date.slice(0, 10)} 公開）` : ""}。`
    : u.newer === false ? "最新です。"
    : `配っている版は ${latest.version} です。`;
  const unread = u.announcements.filter(a => !a.read).length;
  return <section id="setup-update" aria-label="更新とお知らせ">
    <h2>更新とお知らせ</h2>
    <p className="muted">今の版 {u.current ?? "番号なし（アプリから起動していないため。アプリ版では版の番号が出ます）"}{u.checked_at ? ` ・ 最後に確かめた時刻 ${jst(u.checked_at)}` : ""}</p>
    <p className={u.error ? "muted" : undefined}>{status}
      {u.newer && latest?.download_page && <> <a href={latest.download_page} target="_blank" rel="noopener noreferrer">ダウンロードのページを開く</a></>}
    </p>
    {u.newer && latest?.download_page && <p className="muted">ページは招待のメールアドレスで入ります。入れるときは、新しいインストーラを動かします。</p>}
    {latest?.notes && <details><summary>{latest.version} で変わったこと</summary><p className="update-text">{latest.notes}</p></details>}
    <div className="setup-actions">
      <label className="update-switch"><input type="checkbox" checked={u.check} disabled={busy} onChange={e => act(() => updatesApi.settings(e.target.checked))} />更新の確認（起動したときと、1日1回）</label>
      <button type="button" className="secondary" disabled={busy || !u.check} onClick={() => act(updatesApi.check)}>今すぐ確かめる</button>
    </div>
    <details><summary>確認のときに送られるもの</summary>
      <p className="muted">更新の確認のときだけ、配る場所（{u.place}）へ接続します。{u.sends}。データ・使い方の記録も送りません。オフにすると、この接続はしません（新しい版とお知らせも届きません。新しい版は、配るページから手で落として入れられます）。</p>
    </details>
    {error && <p role="alert">{error}</p>}
    <h3>お知らせ{u.announcements.length ? `（${u.announcements.length}件、読んでいないもの ${unread}件）` : ""}</h3>
    {u.announcements.length === 0 ? <p className="muted">お知らせはありません。</p>
      : <ul className="update-list">{[...u.announcements].sort((a, b) => b.date.localeCompare(a.date)).map(a => <li key={a.id}>
        <span className="muted">{a.date}</span>{a.level === "important" && <strong> 重要</strong>}
        <p className="update-text">{a.text}</p>
        {!a.read && <button type="button" className="link-button" disabled={busy} onClick={() => act(() => updatesApi.read(a.id))}>読んだ</button>}
      </li>)}</ul>}
  </section>;
}
