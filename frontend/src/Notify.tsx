import { useEffect, useState } from "react";
import { jst, notifyApi, reportApi, type KeptReport, type NotifyChannel, type NotifyState } from "./api";
import { t as say, useT } from "./i18n";

export const channelLabels: Record<NotifyChannel, string> = { line: "LINE", get mail() { return say("ntf.mail"); } };

export function notifyStateLabel(state: NotifyState[NotifyChannel] | undefined): string {
  if (state === "CONFIGURED") return say("ntf.state.configured");
  if (state === "NOT_PRIVATE") return say("ntf.state.notPrivate");
  if (state === "LOCKED") return say("ntf.state.locked");
  return say("ntf.state.none");
}

/** The outcome of one channel's send, as the report and the test show it. */
export function sentLabel(outcome: string | undefined): string {
  if (outcome === "SENT") return say("ntf.sent");
  if (outcome === "NOT_CONFIGURED" || outcome === undefined) return say("ntf.state.none");
  return say("ntf.sent.fail", { outcome });
}

const messageOf = (e: unknown) => e instanceof Error ? e.message : String(e);

function TestButton({ channel, state }: { channel: NotifyChannel; state: NotifyState | undefined }) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState("");
  return <p>
    <button type="button" className="secondary" disabled={busy || state?.[channel] !== "CONFIGURED"} onClick={() => {
      setBusy(true);
      setResult("");
      notifyApi.test(channel).then(() => setResult(t("ntf.test.done")), e => setResult(messageOf(e))).finally(() => setBusy(false));
    }}>{t("ntf.test", { channel: channelLabels[channel] })}</button>
    {result && <span role="status"> {result}</span>}
  </p>;
}

/** The notification settings of the data settings screen (trading.md §8.2). Credentials are never read back. */
export default function NotifyPanel({ changed }: { changed: () => void }) {
  const t = useT();
  const [state, setState] = useState<NotifyState>();
  const [token, setToken] = useState("");
  const [to, setTo] = useState("");
  const [mail, setMail] = useState({ host: "smtp.gmail.com", port: "465", username: "", password: "", from: "", to: "" });
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  useEffect(() => { notifyApi.state().then(setState, e => setError(messageOf(e))); }, []);
  function save(step: () => Promise<NotifyState>, done: string) {
    setBusy(true);
    setError("");
    setMessage("");
    step().then(next => { setState(next); setMessage(done); changed(); }, e => setError(messageOf(e))).finally(() => setBusy(false));
  }
  return <div className="notify-panel">
    <p className="muted">{t("ntf.lead")}</p>
    <form aria-label={t("ntf.line.form")} onSubmit={e => {
      e.preventDefault();
      save(() => notifyApi.saveLine({ channel_access_token: token.trim(), to: to.trim() }), t("ntf.line.saved"));
      setToken("");
    }}>
      <h3>{t("ntf.line.title", { state: notifyStateLabel(state?.line) })}</h3>
      <p className="muted">{t("ntf.line.how")}</p>
      <fieldset disabled={busy}>
        <label>{t("ntf.line.token")}<input required type="password" autoComplete="off" value={token} onChange={e => setToken(e.target.value)} /></label>
        <label>{t("ntf.line.to")}<input required value={to} onChange={e => setTo(e.target.value)} placeholder="U…" /></label>
        <button type="submit">{t("ntf.line.save")}</button>
      </fieldset>
      <TestButton channel="line" state={state} />
    </form>
    <form aria-label={t("ntf.mail.form")} onSubmit={e => {
      e.preventDefault();
      save(() => notifyApi.saveMail({ ...mail, host: mail.host.trim(), port: Number(mail.port), from: mail.from.trim(), to: mail.to.trim() }), t("ntf.mail.saved"));
      setMail(m => ({ ...m, password: "" }));
    }}>
      <h3>{t("ntf.mail.title", { state: notifyStateLabel(state?.mail) })}</h3>
      <p className="muted">{t("ntf.mail.how")}</p>
      <fieldset disabled={busy}>
        <label>{t("ntf.mail.host")}<input required value={mail.host} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, host: value })); }} /></label>
        <label>{t("ntf.mail.port")}<input required type="number" min={1} max={65535} value={mail.port} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, port: value })); }} /></label>
        <label>{t("ntf.mail.user")}<input required value={mail.username} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, username: value })); }} /></label>
        <label>{t("ntf.mail.password")}<input required type="password" autoComplete="off" value={mail.password} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, password: value })); }} /></label>
        <label>{t("ntf.mail.from")}<input required type="email" value={mail.from} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, from: value })); }} /></label>
        <label>{t("ntf.mail.toAddr")}<input required type="email" value={mail.to} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, to: value })); }} /></label>
        <button type="submit">{t("ntf.mail.save")}</button>
      </fieldset>
      <TestButton channel="mail" state={state} />
    </form>
    {message && <p role="status">{message}</p>}
    {error && <p role="alert">{error}</p>}
  </div>;
}

/** The newest evening report as it was kept, read only: what the notification said (trading.md §8.1). */
export function LatestReport() {
  const t = useT();
  const [report, setReport] = useState<KeptReport | null>();
  const [error, setError] = useState("");
  useEffect(() => { reportApi.latest().then(r => setReport(r.report), e => setError(messageOf(e))); }, []);
  if (error) return <p role="alert">{error}</p>;
  if (report === undefined) return <p role="status">{t("shell.loading")}</p>;
  if (report === null) return <p>{t("ntf.report.none")}</p>;
  const sent = Object.keys(report.sent ?? {}).length === 0
    ? t("ntf.report.noSent")
    : (Object.keys(channelLabels) as NotifyChannel[]).map(c => `${channelLabels[c]} ${sentLabel(report.sent[c])}`).join(t("ntf.report.sep"));
  return <div className="latest-report">
    <p className="muted">{t("ntf.report.line", { day: report.day, at: jst(report.created_at), sent })}</p>
    <pre className="latest-report-text" aria-label={t("ntf.report.text")}>{report.text}</pre>
  </div>;
}
