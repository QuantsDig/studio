// The check for a new version and the announcements (docs/spec/runtime.md 1.9, 段A: told only; the person downloads and installs it).
// The Service reads two small public files once a day and keeps what they said; the screen of this machine shows it in three places:
// a small badge in the header when a newer version is out, one line above the page for an important announcement not read, and the
// section 「更新とお知らせ」 of the data settings. Elsewhere (the API answers 127.0.0.1 only) nothing is shown but a line in the settings.
import { useEffect, useState, useSyncExternalStore } from "react";
import { jst, updatesApi, type Updates } from "./api";
import { t as say, useT } from "./i18n";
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
  const t = useT();
  const [u] = useUpdates();
  if (!u?.newer || !u.latest) return null;
  return <Link href="/setup#setup-update" className="update-badge"><span className="update-badge-long">{t("upd.badge.long", { v: u.latest.version })}</span><span className="update-badge-short" aria-hidden="true">{t("upd.badge.short")}</span></Link>;
}

/** One line above the page: the newest important announcement not read here, with × to mark it read. */
export function ImportantNotice() {
  const t = useT();
  const [u, set] = useUpdates();
  const [error, setError] = useState("");
  const unread = (u?.announcements ?? []).filter(a => a.level === "important" && !a.read).sort((a, b) => b.date.localeCompare(a.date));
  const first = unread[0];
  if (!first) return null;
  const read = async () => {
    try { set(await updatesApi.read(first.id)); } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
  };
  return <p className="update-notice" role="status">
    <span>{t("upd.notice", { date: first.date, text: first.text.split("\n")[0] })}</span>
    {" "}<Link href="/setup#setup-update">{t("upd.notice.more", { more: unread.length > 1 ? t("upd.notice.others", { n: unread.length - 1 }) : "" })}</Link>
    <button type="button" className="link-button update-notice-close" aria-label={t("upd.notice.close")} onClick={read}>×</button>
    {error && <small className="muted"> {error}</small>}
  </p>;
}

/** Why the last check read nothing, in a few words (the codes of runtime.md 1.9). */
export function whyText(code: string): string {
  if (code === "CONNECT") return say("upd.why.connect");
  if (code === "BODY" || code === "NOT_JSON") return say("upd.why.body");
  if (code === "LATEST_MALFORMED") return say("upd.why.malformed");
  if (code === "HTTP_404") return say("upd.why.404");
  if (code.startsWith("HTTP_")) return say("upd.why.http", { code: code.slice(5) });
  return code;
}

/** The section of the data settings: the versions, the last check, the switch, what is sent, and the announcements. */
export function UpdatesSection() {
  const t = useT();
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
    return <section className="setup-basics" id="setup-update" aria-label={t("upd.title")}>
      <div><span>{t("upd.title")}</span>
        <small className="muted">{u === undefined ? t("upd.reading") : onThisMachine() ? t("upd.readFail") : t("upd.elsewhere", { name: SHORT_NAME })}</small></div>
    </section>;
  }
  const latest = u.latest;
  const status = !u.check ? t("upd.st.off")
    : u.error ? t("upd.st.error", { why: whyText(u.error), at: u.checked_at ? t("upd.st.at", { at: jst(u.checked_at) }) : "" })
    : !u.checked_at || !latest ? t("upd.st.never")
    : u.newer ? t("upd.st.newer", { v: latest.version, pub: latest.pub_date ? t("upd.st.pub", { d: latest.pub_date.slice(0, 10) }) : "" })
    : u.newer === false ? t("upd.st.latest")
    : t("upd.st.dist", { v: latest.version });
  const unread = u.announcements.filter(a => !a.read).length;
  return <section id="setup-update" aria-label={t("upd.title")}>
    <h2>{t("upd.title")}</h2>
    <p className="muted">{t("upd.current", { cur: u.current ?? t("upd.current.none"), checked: u.checked_at ? t("upd.current.checked", { at: jst(u.checked_at) }) : "" })}</p>
    <p className={u.error ? "muted" : undefined}>{status}
      {u.newer && latest?.download_page && <> <a href={latest.download_page} target="_blank" rel="noopener noreferrer">{t("upd.download")}</a></>}
    </p>
    {u.newer && latest?.download_page && <p className="muted">{t("upd.download.note")}</p>}
    {latest?.notes && <details><summary>{t("upd.notes", { v: latest.version })}</summary><p className="update-text">{latest.notes}</p></details>}
    <div className="setup-actions">
      <label className="update-switch"><input type="checkbox" checked={u.check} disabled={busy} onChange={e => act(() => updatesApi.settings(e.target.checked))} />{t("upd.switch")}</label>
      <button type="button" className="secondary" disabled={busy || !u.check} onClick={() => act(updatesApi.check)}>{t("upd.checkNow")}</button>
    </div>
    <details><summary>{t("upd.sent.summary")}</summary>
      <p className="muted">{t("upd.sent.body", { place: u.place, sends: u.sends })}</p>
    </details>
    {error && <p role="alert">{error}</p>}
    <h3>{t("upd.notices", { count: u.announcements.length ? t("upd.notices.count", { n: u.announcements.length, u: unread }) : "" })}</h3>
    {u.announcements.length === 0 ? <p className="muted">{t("upd.notices.none")}</p>
      : <ul className="update-list">{[...u.announcements].sort((a, b) => b.date.localeCompare(a.date)).map(a => <li key={a.id}>
        <span className="muted">{a.date}</span>{a.level === "important" && <strong>{t("upd.important")}</strong>}
        <p className="update-text">{a.text}</p>
        {!a.read && <button type="button" className="link-button" disabled={busy} onClick={() => act(() => updatesApi.read(a.id))}>{t("upd.read")}</button>}
      </li>)}</ul>}
  </section>;
}
