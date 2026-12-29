import { useRef, useState } from "react";
import { ApiError, benchApi, type BenchOutgoing, type BenchSent } from "./api";
import { rateText } from "./benchText";
import Modal from "./Modal";

/** Where the results sent are listed (made by the board's own page, design 2026-12-16-bench-ranking). */
export const RANKING_URL = "https://quantsdig.com/bench/";

/** The words of a refusal: the board's own (422, 429) and the Service's. */
function refusal(e: unknown): string {
  if (!(e instanceof ApiError)) return e instanceof Error ? e.message : String(e);
  switch (e.code) {
    case "BENCH_RESULT_CHANGED": return "測った結果が替わりました。もう一度、送る内容を見てから送ってください。";
    case "BENCH_NO_RESULT": return "送れるのは、この画面で今測った回だけです（Service を起動し直すと消えます）。測ってから送ってください。";
    case "BENCH_SEND_UNREACHABLE": return "送り先につながりませんでした。ネットワークを確かめて、あとで送り直してください。";
    case "BENCH_NOT_SENT": return "その結果は、もう取り消されています。";
    case "LAN_LOCAL_ONLY": return "送る・取り消すは、自宅LANの端末からはできません（この機械の画面か、Tailscale 経由で開いた画面からできます）。";
  }
  if (e.status === 429) return `送り先が今日はもう受け付けません（1日の回数の上限）。明日また送れます。${e.message ? `（${e.message}）` : ""}`;
  if (e.status === 422) return `送り先が受け付けませんでした: ${e.message}${e.code ? `（${e.code}）` : ""}`;
  return e.message;
}

function saveJson(name: string, value: unknown) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(value, null, 2), "\n"], { type: "application/json" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}

const sentAt = (at: string) => { const d = new Date(at); return Number.isNaN(d.getTime()) ? at : d.toLocaleString("ja-JP", { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" }); };

/**
 * Sending the latest run to the board of results (design 2026-12-16-bench-ranking, the user): the body the
 * Service would send is shown as it is, and goes only when the person presses; it can be saved as a file instead. The results sent can be
 * withdrawn one by one, and this machine's pseudonymous ID forgotten with all it sent.
 */
export type BenchToSend = { bench: string; name: string; digest: string };
const SINGLE = "fx-sma-1";
/** The bench named to the Service: none for fx-sma-1, so that a build before the benches sent apart still answers. */
const named = (bench: string) => bench === SINGLE ? undefined : bench;

export function BenchSend({ runs }: { runs: BenchToSend[] }) {
  const [open, setOpen] = useState(false);
  const [outgoing, setOutgoing] = useState<Record<string, BenchOutgoing>>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [done, setDone] = useState<Record<string, BenchSent>>();
  const [forgetting, setForgetting] = useState(false);
  const [forgot, setForgot] = useState<number>();
  const opener = useRef<HTMLButtonElement>(null);

  const look = () => {
    setError("");
    return Promise.all(runs.map(r => benchApi.outgoing(named(r.bench)).then(o => [r.bench, o] as const)))
      .then(all => setOutgoing(Object.fromEntries(all)), e => { setOutgoing(undefined); setError(refusal(e)); });
  };
  const show = () => { setOpen(true); setDone(undefined); setRefused({}); void look(); };
  const act = (work: () => Promise<unknown>) => {
    setBusy(true);
    setError("");
    work().catch(e => setError(refusal(e))).finally(() => setBusy(false));
  };
  // One press sends every body shown, one bench after another (the user 2026-12-19); a bench refused (the board may
  // not know a bench yet) is told under its body, and the others still go.
  const [refused, setRefused] = useState<Record<string, string>>({});
  const send = () => act(async () => {
    const sent: Record<string, BenchSent> = {}, no: Record<string, string> = {};
    for (const r of runs) {
      try { sent[r.bench] = await benchApi.send(r.digest, outgoing?.[r.bench]?.seen ?? "", named(r.bench)); }
      catch (e) { no[r.bench] = refusal(e); }
    }
    setDone(sent); setRefused(no);
    await look();
  });
  const withdraw = (id: string) => act(() => benchApi.withdraw(id).then(look));
  const forget = () => act(() => benchApi.forget().then(r => { setForgetting(false); setDone(undefined); setError(""); setOutgoing(undefined); setOpen(false); setForgot(r.deleted); }));
  const digestOf = (bench: string) => { const d = outgoing?.[bench]?.body.digest; return typeof d === "string" ? d : undefined; };
  const same = outgoing !== undefined && runs.every(r => digestOf(r.bench) === r.digest);
  const sentRows = outgoing ? Object.values(outgoing)[0]?.sent ?? [] : [];
  const to = outgoing ? Object.values(outgoing)[0]?.to : undefined;

  return <div className="bench-send">
    <button ref={opener} type="button" className="secondary" onClick={show}>順位のページに送る…</button>
    <small className="muted"> 送る前に、送る中身の全文を出します。押した時だけ送ります。</small>
    {forgot !== undefined && <p role="status" className="muted">この PC の識別を消しました（取り消した結果 {forgot} 件）。次に送ると、別の PC として扱われます。</p>}
    {open && <Modal title="順位のページに送る" opener={opener.current} close={() => setOpen(false)}>
      <p>送るのは下の中身だけです。CPU の型番、OS の種類（Windows・macOS・Linux の別だけ）、SSD の型番と容量（読めた時だけ。シリアル番号は送りません）、この PC の仮名の ID（インストールの後に作った乱数から作ったハッシュ）、版、ベンチの結果です。氏名・メールアドレス・機械の名前・データ・Strategy は送りません。</p>
      <p>順位のページは、利用者が自分の PC で測って送った数字です（自己申告）。確かめているのは、答えが正しいことと、数字どうしが合うことだけです。</p>
      {error && <p role="alert">{error}</p>}
      {!outgoing && !error && <p role="status">送る中身を作っています…</p>}
      {outgoing && <>
        {to && <p className="muted">送り先: <code>{to}</code></p>}
        {runs.length > 1 && <p className="muted">測った{runs.length}つの種目を、種目ごとに1つずつ送ります（順位のページも種目ごとに分かれます）。</p>}
        {runs.map(r => <section key={r.bench} aria-label={`${r.name}の送る中身`}>
          {runs.length > 1 && <h3>{r.name}</h3>}
          <pre className="bench-body" aria-label="送る中身" tabIndex={0}>{JSON.stringify(outgoing[r.bench]?.body, null, 2)}</pre>
          {done?.[r.bench] && <p role="status">{done[r.bench].improved === false
            ? <>前に送った結果{done[r.bench].best_median_ms !== undefined ? `（${done[r.bench].best_median_ms} ms）` : done[r.bench].best_bars_per_second ? `（${rateText(done[r.bench].best_bars_per_second!)} 本/秒）` : ""}の方が速いので、順位は変わりません。</>
            : <>送りました（{done[r.bench].problem}{done[r.bench].official ? "" : "、参考"}）。</>}</p>}
          {refused[r.bench] && <p role="alert">{runs.length > 1 ? `${r.name}: ` : ""}{refused[r.bench]}</p>}
        </section>)}
        {done && Object.keys(done).length + Object.keys(refused).length === runs.length ? <p><a href={RANKING_URL} target="_blank" rel="noopener">順位のページを開く</a></p>
          : <div className="bench-send-actions">
            <button type="button" disabled={busy || !same} onClick={send}>{runs.length > 1 ? `この内容で送る（${runs.length}件）` : "この内容で送る"}</button>
            <button type="button" className="secondary" onClick={() => saveJson(`quantsdig-bench-${runs.map(r => r.digest).join("-")}.json`, runs.length > 1 ? runs.map(r => outgoing[r.bench]?.body) : outgoing[runs[0].bench]?.body)}>送らずにファイルに保存</button>
          </div>}
        {!same && <p role="note" className="muted">見ている結果と送る中身が違います。閉じて開き直してください。</p>}
        {sentRows.length > 0 && <section aria-labelledby="bench-sent-heading">
          <h3 id="bench-sent-heading">この PC から送った結果</h3>
          <ul className="bench-sent">{sentRows.map(s => <li key={s.id}>
            <span>{sentAt(s.sent_at)}・{s.problem}・<code>{s.digest}</code></span>
            <button type="button" className="link" disabled={busy} onClick={() => withdraw(s.id)}>取り消す</button>
          </li>)}</ul>
        </section>}
        <p className="muted bench-note"><a href={RANKING_URL} target="_blank" rel="noopener">順位のページ</a>は自己申告の結果を並べたものです。送り元の IP アドレスの扱いは「データの取り扱い」にあります。</p>
        {!forgetting ? <button type="button" className="link" onClick={() => setForgetting(true)}>この PC の識別を消す…</button>
          : <div role="group" aria-label="この PC の識別を消す" className="bench-forget">
            <p>この PC から送った結果を全部取り消し、仮名の ID を消します。次に送ると、別の PC として扱われます。</p>
            <button type="button" disabled={busy} onClick={forget}>消す</button>
            <button type="button" className="secondary" onClick={() => setForgetting(false)}>やめる</button>
          </div>}
      </>}
    </Modal>}
  </div>;
}
