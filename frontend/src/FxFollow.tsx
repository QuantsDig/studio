import { useEffect, useState } from "react";
import { ApiError, cryptoFollowApi, fxFollowApi, fxTicksApi, providerApi, type FxFollow, type FxFollowLast, type HistoryDataset, type HistoryPlan } from "./api";

/**
 * What differs between the currency pairs' taking in (qql.md 2.9d) and the crypto symbols' (2.9i, the same form): the provider, the
 * market of its history, the Service's entry and the words.
 */
type Kind = { provider: string; market: "FX" | "CRYPTO"; api: typeof fxFollowApi; id: string; title: string; noun: string; unit: string; from: string; off: string; stop: string };
const KINDS: Record<"fx" | "crypto", Kind> = {
  fx: { provider: "gmo-fx", market: "FX", api: fxFollowApi, id: "setup-fx-follow", title: "為替の対象ペア", noun: "ペア", unit: "ペア", from: "GMO", off: "為替の取り込み", stop: "為替の取り込みを止めます" },
  crypto: { provider: "gmo-coin", market: "CRYPTO", api: cryptoFollowApi, id: "setup-crypto-follow", title: "暗号資産の対象銘柄", noun: "銘柄", unit: "銘柄", from: "GMOコイン", off: "暗号資産の取り込み", stop: "暗号資産の取り込みを止めます" },
};
/** The interval offered first when nothing is set yet (the user's choice, 2026-11-27). */
const DEFAULT_EVERY = 15;
/** The requests one round makes at most for a pair (30 batches of 20, fx_follow.rs CATCH_UP × provider_history.rs BATCH_CALLS). */
export const ROUND_CALLS = 600;
const pairText = (pair: string) => pair.replace("_", "/");

/** A day and a minute (JST) of a time the Service sent. */
const dayText = (t: string) => new Date(t).toLocaleDateString("ja-JP", { timeZone: "Asia/Tokyo" });
const minuteText = (t: string) => new Date(t).toLocaleString("ja-JP", { timeZone: "Asia/Tokyo", year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
const messageOf = (e: unknown) => e instanceof Error ? e.message : String(e);

/**
 * The pairs added to the taking in are also added to the rates written down (遅れの計測), for their bars of seconds (the user 2026-12-18
 * 「あー足しときましょうか最悪ローリングすれば」): while it writes down or was never started, up to its most pairs; the days older than
 * half a year roll off. The pairs taken off the taking in are taken off it too, so their places are free; the files
 * written stay. A capture the person stopped stays stopped. The Service changes pairs only by a new start, so a capture going is
 * stopped and started again with its new pairs (a moment's rates are not written down), and stopped when none is left. Says what
 * became of it, or nothing where the Service has no capture or this screen may not change it.
 */
/**
 * Marks a capture stopped here because its last pair was taken off the taking in (not by the person), so that a pair added again
 * starts it again. Kept in this browser only: another browser sees a capture stopped by a person.
 */
const EMPTIED_KEY = "qrp.fx.ticks.emptied";
const emptiedAt = (): number | undefined => { try { const v = Number(localStorage.getItem(EMPTIED_KEY)); return Number.isFinite(v) && v > 0 ? v : undefined; } catch { return undefined; } };
const markEmptied = (at: number | null) => { try { if (at === null) localStorage.removeItem(EMPTIED_KEY); else localStorage.setItem(EMPTIED_KEY, String(at)); } catch { /* the mark is a convenience */ } };

export async function syncTicks(added: string[], removed: string[] = []): Promise<string> {
  if (!added.length && !removed.length) return "";
  try {
    const c = await fxTicksApi.read();
    if (typeof c?.capturing !== "boolean") return "";
    // Stopped here when its last pair was taken off (the stop it made, at the same time): as never started.
    const emptied = !c.capturing && c.stopped === "STOPPED" && c.stopped_at !== null && c.stopped_at === emptiedAt();
    if (!c.capturing && c.started !== null && !emptied) return added.length ? `${added.map(pairText).join("・")} の秒の足は、遅れの計測（止めています）を始めると作れます。` : "";
    if (!c.capturing && !added.length) return "";
    const was = c.capturing ? c.pairs ?? [] : [];
    const dropped = was.filter(p => removed.includes(p));
    const had = was.filter(p => !removed.includes(p));
    const room = Math.max(0, (c.max_pairs ?? 3) - had.length);
    const take = added.filter(p => !had.includes(p)).slice(0, room);
    const left = added.filter(p => !had.includes(p) && !take.includes(p));
    const full = left.length ? `${left.map(pairText).join("・")} は、遅れの計測が${c.max_pairs ?? 3}ペアまでのため書き留めていません（秒の足は作れません）。` : "";
    if (!take.length && !dropped.length) return full;
    const pairs = [...had, ...take];
    const stopped = c.capturing ? await fxTicksApi.stop() : c;
    if (pairs.length) { await fxTicksApi.start(pairs); markEmptied(null); }
    else markEmptied(stopped.stopped_at);
    const began = take.length ? `${take.map(pairText).join("・")} のレートの書き留めも始めました（秒の足のため）。` : "";
    const ended = dropped.length ? `${dropped.map(pairText).join("・")} のレートの書き留めをやめました（書き留めたファイルは残ります）。${pairs.length ? "" : "遅れの計測は止まっています。"}` : "";
    return `${began}${ended}${full}`;
  } catch (e) {
    if (e instanceof ApiError && (e.status === 403 || e.status === 404)) return "";
    return `レートの書き留めを変えられませんでした: ${messageOf(e)}`;
  }
}

/** Why a round was refused, in words, for the codes a person can act on; the code stays for the rest. */
const REFUSED: Record<string, string> = {
  PROVIDER_NOT_APPROVED: "{p} がまだ承認されていないため、取り込めませんでした。プロバイダーの {p} で承認してください",
  PROVIDER_NOT_FOUND: "{p} が置かれていない（プロバイダーの欄にない）ため、取り込めませんでした。プロバイダーの欄に {p} が出ているか見てください。{p} を置かないなら、「変更」で{n}を全部外すと取り込みの設定を止められます",
  PROVIDER_NOT_READY: "{p} につながっていないため、取り込めませんでした。プロバイダーの {p} の状態を見てください",
  TERMS_CONFIRMATION_REQUIRED: "保存の条件がまだ確かめられていないため、取り込めませんでした。「変更」でこの{n}を選び直すと確かめられます",
};
/** What a pair's last round says when it was refused (a code, no price). */
export function refusedText(last: FxFollowLast | null, kind: Kind = KINDS.fx): string | undefined {
  if (!last || last.status === "ok" || last.status === 200 as unknown || !last.code) return undefined;
  return REFUSED[last.code] ? `${REFUSED[last.code].replaceAll("{p}", kind.provider).replaceAll("{n}", kind.noun)}。` : `前の回は断られました（${last.code}）。`;
}

/**
 * The rounds left before a pair has caught up (the plan from where it reached to now, at most ROUND_CALLS requests a round) and the
 * time they take at `every` minutes a round. A guess: the requests a round makes and how long each takes are the provider's.
 */
export function catchUp(calls: number, every: number): { rounds: number; minutes: number } | undefined {
  const rounds = Math.ceil(calls / ROUND_CALLS);
  return rounds <= 1 ? undefined : { rounds, minutes: rounds * every };
}
const hoursText = (minutes: number) => minutes < 90 ? `${minutes}分` : `${Math.round(minutes / 60)}時間`;

/**
 * データ設定「為替の対象ペア」(the user, 2026-12-06 13:25): one choice of pairs for the official 1-minute bars.
 * A pair chosen is taken in at the interval, from where it reached, or from the first bar the provider has when it has none
 * (fx-follow; the history fetch the person did by hand before is the same fetch), so the past and the time it was off fill up by
 * themselves. A pair taken in for the first time needs the storage conditions confirmed once (the person's tick): that first fetch
 * is made here, then the pairs are written. Changing it is the person's own act: the screen shows what will be taken in and asks once more.
 */
export default function FxFollowPanel({ kind: which = "fx" }: { kind?: "fx" | "crypto" }) {
  const kind = KINDS[which];
  const fxFollowApi = kind.api;
  const [follow, setFollow] = useState<FxFollow>();
  const [state, setState] = useState<"loading" | "lan" | "off" | "error" | "ready">("loading");
  const [error, setError] = useState("");
  const [dataset, setDataset] = useState<HistoryDataset | null>();
  const [plans, setPlans] = useState<Record<string, HistoryPlan>>({});
  const [draft, setDraft] = useState<{ every: number; pairs: string[] }>();
  const [confirming, setConfirming] = useState(false);
  const [agreed, setAgreed] = useState(false);
  const [saving, setSaving] = useState("");
  const [note, setNote] = useState("");
  /** The pairs added on this screen: the Service starts them as soon as they are written. */
  const [started, setStarted] = useState<Record<string, "began">>({});
  // While a pair is being taken in or catching up, the rounds' lines are read again every 5 s and how far each is every 30 s,
  // so the screen never sits blank (the user, 12-06 13:27).
  const going = follow?.pairs.some(p => p.last?.going) ?? false;
  const catching = going || Object.keys(started).length > 0 || Object.values(plans).some(p => follow && catchUp(p.calls, follow.every));
  useEffect(() => {
    if (!catching) return;
    const again = setInterval(() => setPlans({}), 30_000);
    const rounds = setInterval(() => fxFollowApi.read().then(f => { if (Array.isArray(f?.pairs)) setFollow(f); }, () => {}), 5_000);
    return () => { clearInterval(again); clearInterval(rounds); };
  }, [catching]);
  const loadDataset = () => providerApi.historyList(kind.provider)
    .then(l => setDataset(l.datasets.find(d => d.market === kind.market && d.relation) ?? null), () => setDataset(null));
  useEffect(() => {
    const ask = new AbortController();
    fxFollowApi.read(ask.signal).then(f => {
      // A Service that does not take FX in (or an older one) has no such answer: show it as not running here.
      if (!Array.isArray(f?.pairs) || !Array.isArray(f?.every_choices) || !Array.isArray(f?.pair_choices)) { setState("off"); return; }
      setFollow(f); setState("ready");
      // The provider's FX dataset (its first bar, its storage conditions), read when there are pairs or the person starts choosing,
      // so a screen with none asks nothing of a provider not approved yet.
      if (f.pairs.length > 0) loadDataset();
    }, e => {
      if (ask.signal.aborted) return;
      if (e instanceof ApiError && e.status === 403) setState("lan");
      else if (e instanceof ApiError && (e.code?.endsWith("_FOLLOW_UNAVAILABLE") || e.status === 404)) setState("off");
      else { setState("error"); setError(messageOf(e)); }
    });
    return () => ask.abort();
  }, []);
  // Each pair's plan from where it reached (no `from`: as the round asks): how far it is, what is left, whether the conditions are confirmed.
  const asked = [...new Set([...(follow?.pairs.map(p => p.pair) ?? []), ...(draft?.pairs ?? [])])];
  useEffect(() => {
    if (!dataset) return;
    let live = true;
    for (const pair of asked.filter(p => !plans[p])) {
      providerApi.historyPlan(kind.provider, { market: dataset.market, id: dataset.id, symbol: pair })
        .then(p => { if (live) setPlans(all => ({ ...all, [pair]: p })); }, () => {});
    }
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dataset, asked.join(","), Object.keys(plans).length === 0]);
  const first = dataset?.granularity?.MIN1?.from;
  const begin = () => {
    if (!follow) return;
    if (dataset === undefined) loadDataset();
    setNote(""); setConfirming(false); setAgreed(false);
    setDraft({ every: follow.on ? follow.every : (follow.every_choices.includes(DEFAULT_EVERY) ? DEFAULT_EVERY : follow.every), pairs: follow.pairs.map(p => p.pair) });
  };
  const had = new Set(follow?.pairs.map(p => p.pair) ?? []);
  const added = draft?.pairs.filter(p => !had.has(p)) ?? [];
  const dropping = draft && draft.pairs.length ? [...had].filter(p => !draft.pairs.includes(p)) : [];
  // The pairs whose storage conditions are not confirmed yet: their first fetch is made here, with the person's tick.
  const unconfirmed = added.filter(p => plans[p]?.storable.value === "CONDITIONAL" && plans[p]?.terms_confirmed === false);
  const conditions = unconfirmed.length ? plans[unconfirmed[0]].storable.conditions ?? [] : [];
  const save = async () => {
    if (!draft || (!dataset && unconfirmed.length)) return;
    setError("");
    try {
      // A pair taken in for the first time: its first batch here, from the provider's first bar, with the person's tick (the rounds
      // would be refused without it); the Service goes on from where it reached. The other pairs added start in the Service as soon
      // as they are written (before it, at the next round).
      const fx = dataset;
      for (const pair of fx ? unconfirmed : []) {
        setSaving(`${pairText(pair)} の保存の条件を記録して、取得を始めています…`);
        await providerApi.historyFetch(kind.provider, { market: fx!.market, id: fx!.id, symbol: pair }, true);
      }
      setStarted(s => ({ ...s, ...Object.fromEntries(added.map(p => [p, "began" as const])) }));
      setSaving("書いています…");
      const f = await fxFollowApi.write(draft.every, draft.pairs.map(pair => ({ provider: kind.provider, pair })));
      setFollow(f); setDraft(undefined); setConfirming(false); setPlans({});
      // Stopping the taking in altogether leaves the capture as it is (it is stopped on its own panel).
      const ticks = f.on && which === "fx" ? await syncTicks(added, [...had].filter(p => !draft.pairs.includes(p))) : "";
      setNote((f.on ? (added.length ? `取り込みを始めました。この後は ${f.every}分ごとです。` : `${f.every}分ごとに取り込みます。`) : "取り込みを止めました。") + (ticks ? ` ${ticks}` : ""));
    } catch (e) {
      setError(messageOf(e));
    } finally { setSaving(""); }
  };
  /** How far a time is from the provider's first bar to now, in % (a rough share: nights and weekends hold no bars). */
  const shareOf = (t: string | null | undefined) => first && t ? Math.max(0, Math.min(100, Math.round((Date.parse(t) - Date.parse(first)) / (Date.now() - Date.parse(first)) * 100))) : undefined;
  const status = (pair: string, last: FxFollowLast | null) => {
    const plan = plans[pair], refused = refusedText(last, kind);
    if (refused) return refused;
    // While a fetch runs, how far it has asked (`last.through`); otherwise the last bar stored (`stored_through`), which stops while
    // the market is closed: the time a round looked up to is said apart, never as the last bar (the user's production check, 12-06 13:48).
    const reached = last?.going ? last.through ?? plan?.stored_through : plan?.stored_through;
    const share = shareOf(reached);
    const bar = share !== undefined ? <progress max={100} value={share} aria-label={`${pairText(pair)} の進み`} /> : null;
    if (last?.going) return <>{bar}取得しています。{reached ? `${minuteText(reached)} の分まで取りました` : "始めました"}{share !== undefined ? `（約${share}%。割合は目安です）` : ""}。</>;
    if (!plan) return started[pair] ? "取得を始めました…" : dataset === null ? "" : "読んでいます…";
    const left = follow && catchUp(plan.calls, follow.every);
    const upTo = reached ? <>最後の足 {minuteText(reached)}</> : <>まだ公式の1分足はありません</>;
    const lead = started[pair] ? "取得を始めました。" : "";
    if (left) return <>{bar}{lead}追い付いている途中です。{upTo}{share !== undefined ? `（約${share}%。割合は目安です）` : ""}。あと{left.rounds}回ほど、{follow!.every}分ごとなら約{hoursText(left.minutes)}の見込み（推測）。</>;
    return <>{lead}{started[pair] ? "追い付きました。" : ""}{upTo}。</>;
  };
  // The time the rounds looked up to, said once for all pairs when it runs past their last bars (the market closed, 12-06 coordinator).
  const lookedUpTo = follow?.pairs.filter(p => !p.last?.going && p.last?.through && plans[p.pair]?.stored_through
    && Date.parse(p.last.through) - Date.parse(plans[p.pair]!.stored_through!) > 15 * 60_000).map(p => p.last!.through!).sort().at(-1);
  return <section className="setup-basics fx-pairs" id={kind.id} aria-label={kind.title}>
    <div>
      <span>{kind.title} {state === "ready" && follow && <strong>{follow.on ? `${follow.pairs.length}${kind.unit}・${follow.every}分ごと` : "まだ選んでいません"}</strong>}</span>
      {state === "loading" && <small className="muted">読込中…</small>}
      {state === "ready" && !draft && lookedUpTo && <small className="fx-follow-looked">休場中など：{minuteText(lookedUpTo)} まで確かめました。足の無い間は、最後の足の時刻のままです。</small>}
      {state === "lan" && <small className="muted">この設定は、自宅LANの端末からは見られません（この機械の画面か、Tailscale 経由で開いた画面で見て変えられます）。</small>}
      {state === "off" && <small className="muted">この起動では、{kind.off}を回していません。</small>}
      {state === "error" && <p role="alert">読めませんでした: {error}</p>}
      {state === "ready" && <small>選んだ{kind.noun}は、{kind.from} の公式の1分足を決めた間隔で取り込みます。選ぶとすぐ取り込みを始め、初めての{kind.noun}は {kind.from} にある最初{first ? `（${dayText(first)}）` : ""}から順に追い付きます。止めていた間の分も次の回でまとめて埋まります。{kind.noun}と間隔（何分ごとか）は「変更」で決めます。試算と成績のもとになるのは、この公式の1分足だけです。</small>}
      {state === "ready" && dataset === null && <small className="muted">{kind.provider} をつなぐと、{kind.noun}ごとにどこまで取り込んだかが出ます（<a href="#setup-providers">プロバイダー</a>）。</small>}
      {state === "ready" && follow && !draft && follow.pairs.length > 0 && <ul className="fx-follow-pairs" aria-label={`対象${kind.noun}`}>
        {follow.pairs.map(p => <li key={`${p.provider}.${p.pair}`}><strong>{pairText(p.pair)}</strong> <small className="muted">{status(p.pair, p.last)}</small></li>)}
      </ul>}
      {draft && follow && !confirming && <div className="fx-follow-edit">
        <fieldset><legend>{kind.noun}（{kind.from} から）</legend>
          {follow.pair_choices.map(pair => <label key={pair}><input type="checkbox" checked={draft.pairs.includes(pair)}
            onChange={e => setDraft({ ...draft, pairs: e.target.checked ? [...draft.pairs, pair] : draft.pairs.filter(x => x !== pair) })} /> {pairText(pair)}</label>)}
        </fieldset>
        <label>間隔 <select aria-label="取り込みの間隔" value={draft.every} onChange={e => setDraft({ ...draft, every: Number(e.target.value) })}>
          {follow.every_choices.map(m => <option key={m} value={m}>{m}分ごと</option>)}
        </select></label>
      </div>}
      {draft && confirming && <div role="status" className="fx-follow-confirm">
        <p>{draft.pairs.length > 0
          ? `${kind.from}（${kind.provider}）から ${draft.pairs.map(pairText).join("・")} の公式の1分足を、${draft.every}分ごとに取り込みます。${added.length ? `新しく選んだ ${added.map(pairText).join("・")} は、押すとすぐ取り込みを始め、取り込んだ所の続きから（まだ無ければ ${kind.from} にある最初から）追い付きます。${which === "fx" ? "秒の足のため、遅れの計測のレートの書き留めにも足します（止めていなければ、上限のペア数まで）。" : ""}` : "押すとすぐ効きます。"}${which === "fx" && dropping.length ? `外す ${dropping.map(pairText).join("・")} は、遅れの計測で書き留めていれば、そこからも外します（書き留めたファイルは残ります）。` : ""}`
          : `${kind.stop}。取り込んだ足は消えません。`}</p>
        {unconfirmed.length > 0 && <div className="provider-terms" role="group" aria-label="保存の条件">
          <p>{unconfirmed.map(pairText).join("・")} は初めて取り込みます。このデータは、次の条件で保存できると宣言されています。</p>
          <ul>{conditions.map(c => <li key={c}>{c}</li>)}</ul>
          <label className="provider-terms-ok"><input type="checkbox" checked={agreed} disabled={Boolean(saving)} onChange={e => setAgreed(e.target.checked)} /> この条件で使います</label>
        </div>}
      </div>}
      {saving && <p role="status">{saving}</p>}
      {state === "ready" && error && <p role="alert">変えられませんでした: {error}</p>}
      {note && <small role="status" className="fx-follow-note">{note}</small>}
    </div>
    {state === "ready" && <div className="setup-actions">
      {!draft && <button className="secondary" onClick={begin}>変更</button>}
      {draft && !confirming && <><button className="secondary" onClick={() => setDraft(undefined)}>やめる</button><button onClick={() => setConfirming(true)}>確認へ</button></>}
      {draft && confirming && <><button className="secondary" disabled={Boolean(saving)} onClick={() => setConfirming(false)}>戻る</button>
        <button disabled={Boolean(saving) || (unconfirmed.length > 0 && !agreed)} onClick={() => void save()}>{draft.pairs.length > 0 ? (unconfirmed.length ? "条件を確かめて取り込む" : "この内容で取り込む") : "取り込みを止める"}</button></>}
    </div>}
  </section>;
}
