// The signals of a crypto symbol (qql.md 2.9i; the user's decision 2026-12-17): saved Strategies of no pair bound
// to the symbol with the spread and carry they are judged with, each on or off, and the calls written down. Nothing is ordered, and
// nothing here leads to an order (no mark, size or account).
import { useEffect, useState } from "react";
import { ApiError, cryptoWatchApi, strategyApi, type CryptoWatchRow, type FxCall, type StrategyVersion } from "./api";
import { callWord, judgedText } from "./FxView";
import { fxMarket, jstText } from "./fxViewLogic";

/** The most Strategies bound to one symbol (the Service refuses a fifth, CRYPTO_WATCH_FULL). */
const MAX_BOUND = 4;
/** How often the bindings are read again while the page is in view (the calls come when the bars are taken in). */
const READ_EVERY = 20_000;
const messageOf = (e: unknown) => e instanceof ApiError || e instanceof Error ? e.message : String(e);
const nameOf = (names: StrategyVersion[], id: string) => names.find(n => n.strategy_id === id)?.name ?? id;
/** A number typed for bps: none when empty, not a number or negative (the Service refuses those too). */
const bpsOf = (text: string): number | undefined => { const v = Number(text); return text.trim() !== "" && Number.isFinite(v) && v >= 0 ? v : undefined; };

/** `onCalls`: the calls of every Strategy bound to the symbol, each time they are read (the chart lays them as the currency chart does). */
export default function CryptoSignals({ symbol, onCalls }: { symbol: string; onCalls?: (calls: FxCall[]) => void }) {
  const [rows, setRows] = useState<CryptoWatchRow[]>();
  const [names, setNames] = useState<StrategyVersion[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [pick, setPick] = useState("");
  const [spread, setSpread] = useState("");
  const [carry, setCarry] = useState("");
  // Refused to a LAN peer (LAN_LOCAL_ONLY): there the part is not shown. This machine and the proxy of public-origin read it.
  const [elsewhere, setElsewhere] = useState(false);
  useEffect(() => {
    const ask = new AbortController();
    const read = () => {
      if (document.visibilityState === "hidden") return;
      cryptoWatchApi.watch(ask.signal).then(r => setRows(r.pairs[symbol]?.bindings ?? []), e => {
        if (ask.signal.aborted) return;
        if (e instanceof ApiError && (e.status === 403 || e.status === 404)) { setElsewhere(true); clearInterval(every); } else setError(messageOf(e));
      });
    };
    read();
    const every = setInterval(read, READ_EVERY);
    // The Strategies that decide no pair (they trade the asset they are given): their newest shown version.
    strategyApi.list().then(r => {
      if (ask.signal.aborted) return;
      setNames(r.strategies.flatMap(x => {
        const latest = x.versions.filter(v => !v.hidden).at(-1) ?? x.versions.at(-1);
        return latest && fxMarket(latest)?.pair === null ? [latest] : [];
      }));
    }, () => {});
    return () => { ask.abort(); clearInterval(every); };
  }, [symbol]);
  useEffect(() => { onCalls?.((rows ?? []).flatMap(b => b.calls)); }, [rows]); // eslint-disable-line react-hooks/exhaustive-deps
  const put = async (id: string, body: { version: number | null; signal: boolean; spread_bps: number; carry_bps_per_day: number }) => {
    setBusy(true); setError("");
    try { setRows((await cryptoWatchApi.bind(symbol, id, body)).pairs[symbol]?.bindings ?? []); return true; }
    catch (e) { setError(messageOf(e)); return false; }
    finally { setBusy(false); }
  };
  if (elsewhere) return null;
  const bound = rows ?? [];
  const offered = names.filter(n => !bound.some(b => b.strategy.id === n.strategy_id));
  const chosen = offered.find(n => n.strategy_id === pick);
  const assumed = { spread: bpsOf(spread), carry: bpsOf(carry) };
  return <section className="fx-signal crypto-signals" aria-label="合図（シグナル）">
    <h3>合図（シグナル）</h3>
    <p className="muted fx-view-note">保存した Strategy のうち、ペアを決めていないものをこの銘柄に結び付けて、合図を判断して記録します。注文は出しません。足を取り込んだ時と、オンにした時に判断します。判断には、結び付けごとに入れたスプレッドと持ち越しの費用（どちらも仮定）を使います。</p>
    {error && <p role="alert" className="fx-view-note">{error}</p>}
    {bound.length > 0 && <div className="table-scroll"><table className="qql-table fx-signal-bound" aria-label="この銘柄に結び付けているStrategy">
      <thead><tr><th>Strategy・版</th><th>仮定</th><th>シグナル</th><th>最後の合図</th><th></th></tr></thead>
      <tbody>{bound.map(b => {
        const same = { spread_bps: b.spread_bps, carry_bps_per_day: b.carry_bps_per_day };
        const last = b.calls[0];
        return <tr key={b.strategy.id}>
          <td>{nameOf(names, b.strategy.id)}（{b.strategy.id} 版{b.strategy.version}）</td>
          <td>スプレッド {b.spread_bps} bps・持ち越し {b.carry_bps_per_day} bps/日</td>
          <td><button type="button" className={b.signal ? undefined : "secondary"} aria-pressed={b.signal} aria-label={`${nameOf(names, b.strategy.id)} のシグナル`} disabled={busy}
            onClick={() => put(b.strategy.id, { version: b.strategy.version, signal: !b.signal, ...same })}>{b.signal ? "オン" : "オフ"}</button></td>
          <td className="num">{b.error ? "判断が止まっています" : !b.signal ? "オフ" : last ? `${callWord(last)} ${jstText(last.decided).slice(5)}` : "オン（まだなし）"}</td>
          <td><button type="button" className="link-button" aria-label={`${nameOf(names, b.strategy.id)} を外す`} disabled={busy}
            onClick={() => put(b.strategy.id, { version: null, signal: false, ...same })}>外す</button></td>
        </tr>;
      })}</tbody>
    </table></div>}
    {bound.filter(b => b.signal || b.error).map(b => <p key={b.strategy.id} className={b.error ? "fx-view-note" : "muted fx-view-note"} role={b.error ? "alert" : "status"}>
      {nameOf(names, b.strategy.id)}: {judgedText({ ...b, auto: null }, Date.now())}
    </p>)}
    {rows && bound.length < MAX_BOUND && (offered.length > 0 ? <div className="fx-signal-row crypto-signals-add">
      <label>Strategy <select value={pick} onChange={e => setPick(e.target.value)}>
        <option value="">選ぶ</option>
        {offered.map(n => <option key={n.strategy_id} value={n.strategy_id}>{n.name}（{n.strategy_id} 版{n.version}）</option>)}
      </select></label>
      <label>スプレッド（bps、仮定） <input inputMode="decimal" value={spread} onChange={e => setSpread(e.target.value)} size={6} /></label>
      <label>持ち越しの費用（bps/日、仮定） <input inputMode="decimal" value={carry} onChange={e => setCarry(e.target.value)} size={6} /></label>
      <button type="button" disabled={busy || !chosen || assumed.spread === undefined || assumed.carry === undefined}
        onClick={async () => { if (chosen && await put(chosen.strategy_id, { version: chosen.version, signal: false, spread_bps: assumed.spread!, carry_bps_per_day: assumed.carry! })) setPick(""); }}>この銘柄に結び付ける</button>
      <span className="muted">結び付けた後に、シグナルをオンにします。スプレッドと持ち越しの費用は空にできません（決まった値は置きません）。</span>
    </div> : names.length > 0 ? <p className="muted fx-view-note">ペアを決めない Strategy は、全部この銘柄に結び付けています。</p>
      : <p className="muted fx-view-note">結び付けられる Strategy がありません。ペアを決めない Strategy（{"market(fx, frame = …)"} で asset を書かないもの）を Strategy の画面で保存すると、ここに出ます。</p>)}
    {rows && bound.length >= MAX_BOUND && <p className="muted fx-view-note">1つの銘柄に結び付けられるのは{MAX_BOUND}本までです。どれかを外すと結び付けられます。</p>}
    {bound.filter(b => b.calls.length > 0).map(b => <details key={b.strategy.id} className="crypto-signal-calls">
      <summary>{nameOf(names, b.strategy.id)} の記録した合図（新しい順、{b.calls.length}件{b.total_calls > b.calls.length ? ` / 全${b.total_calls.toLocaleString()}件` : ""}）</summary>
      <ul className="fx-view-note">{b.calls.map(c => <li key={`${c.decided}-${c.entry}`}>
        {jstText(c.decided)}: {callWord(c)}（版{c.strategy.version}・{c.filled === null || c.price === null ? "次の足の始値を待っています" : `約定 ${jstText(c.filled, false)}・仮定のスプレッド込みの値 ${c.price.toLocaleString()}`}）
      </li>)}</ul>
    </details>)}
  </section>;
}
