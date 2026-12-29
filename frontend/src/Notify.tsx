import { useEffect, useState } from "react";
import { jst, notifyApi, reportApi, type KeptReport, type NotifyChannel, type NotifyState } from "./api";

export const channelLabels: Record<NotifyChannel, string> = { line: "LINE", mail: "メール" };

export function notifyStateLabel(state: NotifyState[NotifyChannel] | undefined): string {
  if (state === "CONFIGURED") return "設定済み";
  if (state === "NOT_PRIVATE") return "資格情報ファイルの権限を直してください";
  if (state === "LOCKED") return "このPCでは開けません。入れ直してください";
  return "未設定";
}

/** The outcome of one channel's send, as the report and the test show it. */
export function sentLabel(outcome: string | undefined): string {
  if (outcome === "SENT") return "送信済み";
  if (outcome === "NOT_CONFIGURED" || outcome === undefined) return "未設定";
  return `送信できませんでした（${outcome}）`;
}

const messageOf = (e: unknown) => e instanceof Error ? e.message : String(e);

function TestButton({ channel, state }: { channel: NotifyChannel; state: NotifyState | undefined }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState("");
  return <p>
    <button type="button" className="secondary" disabled={busy || state?.[channel] !== "CONFIGURED"} onClick={() => {
      setBusy(true);
      setResult("");
      notifyApi.test(channel).then(() => setResult("テスト送信しました。届いたか確かめてください。"), e => setResult(messageOf(e))).finally(() => setBusy(false));
    }}>テスト送信（{channelLabels[channel]}）</button>
    {result && <span role="status"> {result}</span>}
  </p>;
}

/** The notification settings of the data settings screen (trading.md §8.2). Credentials are never read back. */
export default function NotifyPanel({ changed }: { changed: () => void }) {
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
    <p className="muted">日次取得の後に作る夕方のレポートを、設定した送り先に送ります。入れた資格情報は画面に表示しません（変えるときは入れ直します）。</p>
    <form aria-label="LINEの設定" onSubmit={e => {
      e.preventDefault();
      save(() => notifyApi.saveLine({ channel_access_token: token.trim(), to: to.trim() }), "LINEの送り先を保存しました。");
      setToken("");
    }}>
      <h3>LINE（{notifyStateLabel(state?.line)}）</h3>
      <p className="muted">LINE DevelopersでMessaging APIのチャネルを作り、チャネルアクセストークン（長期）と、チャネル基本設定の「あなたのユーザーID」を入れます。公式アカウントを自分で友だち追加しておきます。</p>
      <fieldset disabled={busy}>
        <label>チャネルアクセストークン<input required type="password" autoComplete="off" value={token} onChange={e => setToken(e.target.value)} /></label>
        <label>送り先のユーザーID<input required value={to} onChange={e => setTo(e.target.value)} placeholder="U…" /></label>
        <button type="submit">LINEを保存</button>
      </fieldset>
      <TestButton channel="line" state={state} />
    </form>
    <form aria-label="メールの設定" onSubmit={e => {
      e.preventDefault();
      save(() => notifyApi.saveMail({ ...mail, host: mail.host.trim(), port: Number(mail.port), from: mail.from.trim(), to: mail.to.trim() }), "メールの送り先を保存しました。");
      setMail(m => ({ ...m, password: "" }));
    }}>
      <h3>メール（{notifyStateLabel(state?.mail)}）</h3>
      <p className="muted">SMTPで送ります（ポート465はTLS、それ以外はSTARTTLS）。Gmailなら2段階認証を有効にして作る「アプリ パスワード」を使います。</p>
      <fieldset disabled={busy}>
        <label>SMTPホスト<input required value={mail.host} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, host: value })); }} /></label>
        <label>ポート<input required type="number" min={1} max={65535} value={mail.port} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, port: value })); }} /></label>
        <label>ユーザー名<input required value={mail.username} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, username: value })); }} /></label>
        <label>パスワード<input required type="password" autoComplete="off" value={mail.password} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, password: value })); }} /></label>
        <label>送信元アドレス<input required type="email" value={mail.from} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, from: value })); }} /></label>
        <label>送り先アドレス<input required type="email" value={mail.to} onChange={e => { const value = e.target.value; setMail(m => ({ ...m, to: value })); }} /></label>
        <button type="submit">メールを保存</button>
      </fieldset>
      <TestButton channel="mail" state={state} />
    </form>
    {message && <p role="status">{message}</p>}
    {error && <p role="alert">{error}</p>}
  </div>;
}

/** The newest evening report as it was kept, read only: what the notification said (trading.md §8.1). */
export function LatestReport() {
  const [report, setReport] = useState<KeptReport | null>();
  const [error, setError] = useState("");
  useEffect(() => { reportApi.latest().then(r => setReport(r.report), e => setError(messageOf(e))); }, []);
  if (error) return <p role="alert">{error}</p>;
  if (report === undefined) return <p role="status">読み込んでいます…</p>;
  if (report === null) return <p>まだレポートがありません。日次の計算が終わると、その日の分が1つできます。</p>;
  const sent = Object.keys(report.sent ?? {}).length === 0
    ? "送信の記録はまだありません"
    : (Object.keys(channelLabels) as NotifyChannel[]).map(c => `${channelLabels[c]} ${sentLabel(report.sent[c])}`).join("・");
  return <div className="latest-report">
    <p className="muted">{report.day} の分（{jst(report.created_at)} に作成）・{sent}</p>
    <pre className="latest-report-text" aria-label="レポートの本文">{report.text}</pre>
  </div>;
}
