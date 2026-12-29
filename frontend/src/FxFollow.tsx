import { useEffect, useState } from "react";
import { keyOf, plural, t as say, useT, type MessageKey } from "./i18n";
import { tn } from "./i18n/nodes";
import { localeOf } from "./i18n/fmt";
import { ApiError, cryptoFollowApi, fxFollowApi, fxTicksApi, providerApi, type FxFollow, type FxFollowLast, type HistoryDataset, type HistoryPlan } from "./api";

/**
 * What differs between the currency pairs' taking in (qql.md 2.9d) and the crypto symbols' (2.9i, the same form): the provider, the
 * market of its history, the Service's entry and the words.
 */
type Kind = { which: "fx" | "crypto"; provider: string; market: "FX" | "CRYPTO"; api: typeof fxFollowApi; id: string; title: MessageKey; noun: MessageKey; head: MessageKey; from: MessageKey; off: MessageKey; stop: MessageKey; one: MessageKey; other: MessageKey };
const KINDS: Record<"fx" | "crypto", Kind> = {
  fx: { which: "fx", provider: "gmo-fx", market: "FX", api: fxFollowApi, id: "setup-fx-follow", title: keyOf("fol.fx.title"), noun: keyOf("fol.fx.noun"), head: keyOf("fol.fx.head"), from: keyOf("fol.fx.from"), off: keyOf("fol.fx.off"), stop: keyOf("fol.fx.stop"), one: keyOf("fol.fx.count.one"), other: keyOf("fol.fx.count.other") },
  crypto: { which: "crypto", provider: "gmo-coin", market: "CRYPTO", api: cryptoFollowApi, id: "setup-crypto-follow", title: keyOf("fol.crypto.title"), noun: keyOf("fol.crypto.noun"), head: keyOf("fol.crypto.head"), from: keyOf("fol.crypto.from"), off: keyOf("fol.crypto.off"), stop: keyOf("fol.crypto.stop"), one: keyOf("fol.crypto.count.one"), other: keyOf("fol.crypto.count.other") },
};
/** The interval offered first when nothing is set yet (the user's choice, 2026-11-27). */
const DEFAULT_EVERY = 15;
/** The requests one round makes at most for a pair (30 batches of 20, fx_follow.rs CATCH_UP × provider_history.rs BATCH_CALLS). */
export const ROUND_CALLS = 600;
const pairText = (pair: string) => pair.replace("_", "/");

/** A day and a minute (JST) of a time the Service sent. */
const dayText = (t: string) => new Date(t).toLocaleDateString(localeOf(), { timeZone: "Asia/Tokyo" });
const minuteText = (t: string) => new Date(t).toLocaleString(localeOf(), { timeZone: "Asia/Tokyo", year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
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
    if (!c.capturing && c.started !== null && !emptied) return added.length ? say("fol.sync.stopped", { pairs: added.map(pairText).join(say("fol.sep")) }) : "";
    if (!c.capturing && !added.length) return "";
    const was = c.capturing ? c.pairs ?? [] : [];
    const dropped = was.filter(p => removed.includes(p));
    const had = was.filter(p => !removed.includes(p));
    const room = Math.max(0, (c.max_pairs ?? 3) - had.length);
    const take = added.filter(p => !had.includes(p)).slice(0, room);
    const left = added.filter(p => !had.includes(p) && !take.includes(p));
    const full = left.length ? say("fol.sync.full", { pairs: left.map(pairText).join(say("fol.sep")), max: c.max_pairs ?? 3 }) : "";
    if (!take.length && !dropped.length) return full;
    const pairs = [...had, ...take];
    const stopped = c.capturing ? await fxTicksApi.stop() : c;
    if (pairs.length) { await fxTicksApi.start(pairs); markEmptied(null); }
    else markEmptied(stopped.stopped_at);
    const began = take.length ? say("fol.sync.began", { pairs: take.map(pairText).join(say("fol.sep")) }) : "";
    const ended = dropped.length ? say("fol.sync.ended", { pairs: dropped.map(pairText).join(say("fol.sep")), stopped: pairs.length ? "" : say("fol.sync.lagStopped") }) : "";
    return `${began}${ended}${full}`;
  } catch (e) {
    if (e instanceof ApiError && (e.status === 403 || e.status === 404)) return "";
    return say("fol.sync.fail", { error: messageOf(e) });
  }
}

/** Why a round was refused, in words, for the codes a person can act on; the code stays for the rest. */
const REFUSED: Record<string, MessageKey> = {
  PROVIDER_NOT_APPROVED: keyOf("fol.refused.approved"),
  PROVIDER_NOT_FOUND: keyOf("fol.refused.notFound"),
  PROVIDER_NOT_READY: keyOf("fol.refused.notReady"),
  TERMS_CONFIRMATION_REQUIRED: keyOf("fol.refused.terms"),
};
/** What a pair's last round says when it was refused (a code, no price). */
export function refusedText(last: FxFollowLast | null, kind: Kind = KINDS.fx): string | undefined {
  if (!last || last.status === "ok" || last.status === 200 as unknown || !last.code) return undefined;
  return REFUSED[last.code] ? say("fol.refused.line", { text: say(REFUSED[last.code], { p: kind.provider, n: say(kind.noun) }) }) : say("fol.refused.other", { code: last.code });
}

/**
 * The rounds left before a pair has caught up (the plan from where it reached to now, at most ROUND_CALLS requests a round) and the
 * time they take at `every` minutes a round. A guess: the requests a round makes and how long each takes are the provider's.
 */
export function catchUp(calls: number, every: number): { rounds: number; minutes: number } | undefined {
  const rounds = Math.ceil(calls / ROUND_CALLS);
  return rounds <= 1 ? undefined : { rounds, minutes: rounds * every };
}
const hoursText = (minutes: number) => minutes < 90 ? say("fol.min", { n: minutes }) : say("fol.hours", { n: Math.round(minutes / 60) });

/**
 * データ設定「為替の対象ペア」(the user, 2026-12-06 13:25): one choice of pairs for the official 1-minute bars.
 * A pair chosen is taken in at the interval, from where it reached, or from the first bar the provider has when it has none
 * (fx-follow; the history fetch the person did by hand before is the same fetch), so the past and the time it was off fill up by
 * themselves. A pair taken in for the first time needs the storage conditions confirmed once (the person's tick): that first fetch
 * is made here, then the pairs are written. Changing it is the person's own act: the screen shows what will be taken in and asks once more.
 */
export default function FxFollowPanel({ kind: which = "fx" }: { kind?: "fx" | "crypto" }) {
  const t = useT();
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
        setSaving(t("fol.saving.terms", { pair: pairText(pair) }));
        await providerApi.historyFetch(kind.provider, { market: fx!.market, id: fx!.id, symbol: pair }, true);
      }
      setStarted(s => ({ ...s, ...Object.fromEntries(added.map(p => [p, "began" as const])) }));
      setSaving(t("fol.saving"));
      const f = await fxFollowApi.write(draft.every, draft.pairs.map(pair => ({ provider: kind.provider, pair })));
      setFollow(f); setDraft(undefined); setConfirming(false); setPlans({});
      // Stopping the taking in altogether leaves the capture as it is (it is stopped on its own panel).
      const ticks = f.on && which === "fx" ? await syncTicks(added, [...had].filter(p => !draft.pairs.includes(p))) : "";
      setNote((f.on ? (added.length ? t("fol.note.began", { every: f.every }) : t("fol.note.every", { every: f.every })) : t("fol.note.stopped")) + (ticks ? ` ${ticks}` : ""));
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
    const bar = share !== undefined ? <progress max={100} value={share} aria-label={t("fol.st.progress", { pair: pairText(pair) })} /> : null;
    const shareText = share !== undefined ? t("fol.st.share", { n: share }) : "";
    if (last?.going) return <>{bar}{t("fol.st.going", { reached: reached ? t("fol.st.upTo", { at: minuteText(reached) }) : t("fol.st.began"), share: shareText })}</>;
    if (!plan) return started[pair] ? t("fol.st.started") : dataset === null ? "" : t("fol.st.reading");
    const left = follow && catchUp(plan.calls, follow.every);
    const upTo = reached ? t("fol.st.last", { at: minuteText(reached) }) : t("fol.st.none");
    const lead = started[pair] ? t("fol.st.lead") : "";
    if (left) return <>{bar}{t("fol.st.catching", { lead, upTo, share: shareText, rounds: left.rounds, every: follow!.every, time: hoursText(left.minutes) })}</>;
    return <>{t("fol.st.caught", { lead, caught: started[pair] ? t("fol.st.caughtUp") : "", upTo })}</>;
  };
  // The time the rounds looked up to, said once for all pairs when it runs past their last bars (the market closed, 12-06 coordinator).
  const lookedUpTo = follow?.pairs.filter(p => !p.last?.going && p.last?.through && plans[p.pair]?.stored_through
    && Date.parse(p.last.through) - Date.parse(plans[p.pair]!.stored_through!) > 15 * 60_000).map(p => p.last!.through!).sort().at(-1);
  return <section className="setup-basics fx-pairs" id={kind.id} aria-label={t(kind.title)}>
    <div>
      <span>{t(kind.title)} {state === "ready" && follow && <strong>{follow.on ? t("fol.summary", { count: plural(follow.pairs.length, { one: t(kind.one, { n: follow.pairs.length }), other: t(kind.other, { n: follow.pairs.length }) }), every: follow.every }) : t("fol.none")}</strong>}</span>
      {state === "loading" && <small className="muted">{t("setup.loading")}</small>}
      {state === "ready" && !draft && lookedUpTo && <small className="fx-follow-looked">{t("fol.looked", { at: minuteText(lookedUpTo) })}</small>}
      {state === "lan" && <small className="muted">{t("fol.lan")}</small>}
      {state === "off" && <small className="muted">{t("fol.off", { off: t(kind.off) })}</small>}
      {state === "error" && <p role="alert">{t("fol.readFail", { error })}</p>}
      {state === "ready" && <small>{t("fol.body", { noun: t(kind.noun), from: t(kind.from), day: first ? t("fol.body.day", { day: dayText(first) }) : "" })}</small>}
      {state === "ready" && dataset === null && <small className="muted">{tn("fol.connect", { provider: kind.provider, noun: t(kind.noun), link: <a href="#setup-providers">{t("fol.providers")}</a> })}</small>}
      {state === "ready" && follow && !draft && follow.pairs.length > 0 && <ul className="fx-follow-pairs" aria-label={t("fol.list.label", { noun: t(kind.noun) })}>
        {follow.pairs.map(p => <li key={`${p.provider}.${p.pair}`}><strong>{pairText(p.pair)}</strong> <small className="muted">{status(p.pair, p.last)}</small></li>)}
      </ul>}
      {draft && follow && !confirming && <div className="fx-follow-edit">
        <fieldset><legend>{t("fol.legend", { head: t(kind.head), from: t(kind.from) })}</legend>
          {follow.pair_choices.map(pair => <label key={pair}><input type="checkbox" checked={draft.pairs.includes(pair)}
            onChange={e => setDraft({ ...draft, pairs: e.target.checked ? [...draft.pairs, pair] : draft.pairs.filter(x => x !== pair) })} /> {pairText(pair)}</label>)}
        </fieldset>
        <label>{t("fol.every.label")}<select aria-label={t("fol.every.aria")} value={draft.every} onChange={e => setDraft({ ...draft, every: Number(e.target.value) })}>
          {follow.every_choices.map(m => <option key={m} value={m}>{t("fol.every.opt", { m })}</option>)}
        </select></label>
      </div>}
      {draft && confirming && <div role="status" className="fx-follow-confirm">
        <p>{draft.pairs.length > 0
          ? t("fol.confirm.base", { from: t(kind.from), provider: kind.provider, pairs: draft.pairs.map(pairText).join(t("fol.sep")), every: draft.every,
            tail: added.length ? t("fol.confirm.added", { added: added.map(pairText).join(t("fol.sep")), from: t(kind.from), ticks: which === "fx" ? t("fol.confirm.ticks") : "" }) : t("fol.confirm.now"),
            drop: which === "fx" && dropping.length ? t("fol.confirm.drop", { dropping: dropping.map(pairText).join(t("fol.sep")) }) : "" })
          : t("fol.confirm.stop", { stop: t(kind.stop) })}</p>
        {unconfirmed.length > 0 && <div className="provider-terms" role="group" aria-label={t("fol.terms.label")}>
          <p>{t("fol.terms.first", { pairs: unconfirmed.map(pairText).join(t("fol.sep")) })}</p>
          <ul>{conditions.map(c => <li key={c}>{c}</li>)}</ul>
          <label className="provider-terms-ok"><input type="checkbox" checked={agreed} disabled={Boolean(saving)} onChange={e => setAgreed(e.target.checked)} />{t("fol.terms.ok")}</label>
        </div>}
      </div>}
      {saving && <p role="status">{saving}</p>}
      {state === "ready" && error && <p role="alert">{t("fol.changeFail", { error })}</p>}
      {note && <small role="status" className="fx-follow-note">{note}</small>}
    </div>
    {state === "ready" && <div className="setup-actions">
      {!draft && <button className="secondary" onClick={begin}>{t("fol.change")}</button>}
      {draft && !confirming && <><button className="secondary" onClick={() => setDraft(undefined)}>{t("fol.cancel")}</button><button onClick={() => setConfirming(true)}>{t("fol.review")}</button></>}
      {draft && confirming && <><button className="secondary" disabled={Boolean(saving)} onClick={() => setConfirming(false)}>{t("fol.back")}</button>
        <button disabled={Boolean(saving) || (unconfirmed.length > 0 && !agreed)} onClick={() => void save()}>{draft.pairs.length > 0 ? (unconfirmed.length ? t("fol.go.terms") : t("fol.go")) : t("fol.go.stop")}</button></>}
    </div>}
  </section>;
}
