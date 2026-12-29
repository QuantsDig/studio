import { useEffect, useState } from "react";
import { PlanRanges } from "./DataCheck";
import { setupApi, jst, jstClock, type Daily, type Plan, type Snapshot, type Task } from "./api";
import { docsTitle } from "./handbookWeb";
import { helpHref } from "./ScreenHelp";
import { keyOf, t, useT } from "./i18n";
import { num } from "./i18n/fmt";

type LastRun = NonNullable<Daily["last_run"]>;

function lastRunText(run: LastRun): string {
  switch (run.outcome) {
    case "QUEUED": return t("acq.run.queued", { task: run.task ?? "" });
    case "UP_TO_DATE": return t("acq.run.upToDate");
    case "NOT_PUBLISHED": return run.retry_at ? t("acq.run.notPublishedRetry", { at: jstClock(run.retry_at) }) : t("acq.run.notPublished");
    default: return t("acq.run.failed", { outcome: run.outcome });
  }
}

function computeText(compute: Daily["compute"]): string {
  if (!compute) return t("acq.compute.none");
  if (compute.outcome === "DONE") return t("acq.compute.done", { day: compute.day, at: jst(compute.at) });
  const again = compute.retry_at ? t("acq.compute.again", { at: jstClock(compute.retry_at) }) : t("acq.compute.noAgain");
  return t("acq.compute.failed", { day: compute.day, attempts: compute.attempts, at: jst(compute.at), again });
}
import { TaskList } from "./Tasks";

export function credentialText(credential: Snapshot["jquants"]["credential"]): string {
  return t({
    CONFIGURED: keyOf("acq.cred.CONFIGURED"),
    MISSING: keyOf("acq.cred.MISSING"),
    NOT_PRIVATE: keyOf("acq.cred.notPrivate"),
    LOCKED: keyOf("acq.cred.LOCKED"),
  }[credential]);
}

/** Runs `action` with a busy flag, showing its error or nothing. */
export function useAction(): [boolean, string, (action: () => Promise<string>) => Promise<void>] {
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  async function run(action: () => Promise<string>) {
    setBusy(true);
    setMessage("");
    try {
      setMessage(await action());
    } catch (error) {
      setMessage(String(error instanceof Error ? error.message : error));
    } finally {
      setBusy(false);
    }
  }
  return [busy, message, run];
}

/** Minutes as 「N時間M分」. */
export function duration(minutes: number): string {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return hours === 0 ? t("acq.dur.min", { m: rest }) : rest === 0 ? t("acq.dur.hour", { h: hours }) : t("acq.dur.hourMin", { h: hours, m: rest });
}

/** The order of the work in this panel, with what is done; the first not done is the current one. Words, not colour, tell the state. */
function Steps({ steps }: { steps: { label: string; done: boolean }[] }) {
  useT();
  const current = steps.findIndex(s => !s.done);
  return <ol className="setup-steps" aria-label={t("acq.steps.label")}>
    {steps.map((step, i) => <li key={step.label} aria-current={i === current ? "step" : undefined}>
      {step.label}<small className="muted">{step.done ? t("acq.steps.done") : i === current ? t("acq.steps.current") : ""}</small>
    </li>)}
  </ol>;
}

/** J-Quants: the key, the plan's request limit, the connection check, and plan → Confirm. */
/** Said before a fetch is confirmed over data this machine cannot open (docs/spec/data.md 4.14). */
export const unreadableNote = () => t("acq.unreadable");

/** What was done with it, after the confirmation. */
export const setAsideText = (name?: string | null) => name ? t("acq.setAside", { name }) : "";

export default function AcquisitionPanel({ jquants, tasks, changed, keyMissing }: {
  jquants: Snapshot["jquants"];
  /** The data held is sealed with a key that is not on this machine. */
  keyMissing?: boolean;
  tasks: Task[];
  changed: () => Promise<void>;
}) {
  const t = useT();
  const connection = jquants.connection;
  const verified = connection?.ok ? connection : undefined;
  const [apiKey, setApiKey] = useState("");
  const [perMinute, setPerMinute] = useState(String(jquants.rate_limit_per_minute ?? ""));
  const [from, setFrom] = useState(verified?.start ?? "");
  const [to, setTo] = useState(verified?.end ?? "");
  const [daily, setDaily] = useState(jquants.daily.enabled);
  const [plan, setPlan] = useState<Plan>();
  const [busy, message, run] = useAction();
  useEffect(() => {
    setFrom(verified?.start ?? "");
    setTo(verified?.end ?? "");
    setPlan(undefined);
  }, [connection?.checked_at]);
  const configured = jquants.credential === "CONFIGURED";
  const lastRun = jquants.daily.last_run;
  return (
    <section aria-label={t("acq.jq.aria")}>
      <h2>{t("acq.jq.title")}</h2>
      <Steps steps={[
        { label: t("acq.step.key"), done: configured },
        { label: t("acq.step.connect"), done: Boolean(verified) },
        { label: t("acq.step.plan"), done: Boolean(plan) || tasks.length > 0 },
        { label: t("acq.step.start"), done: tasks.length > 0 },
      ]} />
      <p>{t("acq.jq.source")}</p>
      <p className="muted">{t("acq.jq.cancelNote")}<a href={helpHref({ chapter: "02-data", heading: t("acq.jq.helpHeading") })} target="_blank" rel="noopener" title={docsTitle()}>{t("acq.jq.helpLink")}</a></p>
      <p role={jquants.credential === "NOT_PRIVATE" ? "alert" : undefined}>{credentialText(jquants.credential)}</p>
      <form onSubmit={event => {
        event.preventDefault();
        const submitted = apiKey;
        setApiKey("");
        void run(async () => {
          await setupApi.saveCredential(submitted);
          setPlan(undefined);
          await changed();
          return t("acq.jq.keySaved");
        });
      }}>
        <label>{t("acq.jq.keyLabel")}<input type="password" autoComplete="off" spellCheck={false} maxLength={4096} value={apiKey} onChange={e => setApiKey(e.target.value)} /></label>
        <button disabled={busy || !apiKey}>{t("acq.jq.keySave")}</button>
      </form>
      <form onSubmit={event => {
        event.preventDefault();
        void run(async () => {
          await setupApi.saveRateLimit(Number(perMinute));
          // The plan's time estimate was made at the previous limit.
          setPlan(undefined);
          await changed();
          return t("acq.jq.limitSaved");
        });
      }}>
        <label>{t("acq.jq.limitLabel")}<input type="number" min={1} step={1} required value={perMinute} onChange={e => setPerMinute(e.target.value)} /></label>
        <p className="muted">{t("acq.jq.limitNote")}</p>
        <PlanRanges />
        {jquants.rate_limit_error && <p role="alert">{t("acq.jq.limitError", { error: jquants.rate_limit_error })}</p>}
        <button className="secondary" disabled={busy || !perMinute}>{t("acq.jq.limitSave")}</button>
      </form>

      <button disabled={busy || !configured} onClick={() => void run(async () => {
        const result = await setupApi.checkJquants();
        await changed();
        return result.ok ? t("acq.jq.checked") : "";
      })}>{t("acq.jq.check")}</button>
      {verified
        ? <p>{t("acq.jq.connected", { from: verified.start, to: verified.end, latest: verified.end, at: jst(verified.checked_at) })}</p>
        : connection && !connection.ok
          ? <p role="alert">{t("acq.jq.cannot", { error: connection.error })}{connection.error === "JQUANTS_HTTP_401" && t("acq.jq.keyHint")}</p>
          : <p>{t("acq.jq.checkFirst")}</p>}

      <fieldset disabled={busy || !verified} onChange={() => setPlan(undefined)}>
        <label className="setup-option">{t("acq.from")}<input type="date" min={verified?.start} max={verified?.end} value={from} onChange={e => setFrom(e.target.value)} /></label>
        <label className="setup-option">{t("acq.to")}<input type="date" min={verified?.start} max={verified?.end} value={to} onChange={e => setTo(e.target.value)} /></label>
        <label className="setup-option"><input type="checkbox" checked={daily} onChange={e => setDaily(e.target.checked)} />{t("acq.jq.dailyOption", { hour: jquants.daily_hour_jst })}</label>
      </fieldset>
      <p className="muted">{t("acq.jq.perDay")}</p>
      <button disabled={busy || !verified || !from || !to} onClick={() => void run(async () => {
        setPlan(await setupApi.plan({ source: "jquants", from, to, daily }));
        return "";
      })}>{t("acq.plan.check")}</button>
      {plan && (
        <div role="group" aria-label={t("acq.plan.aria")}>
          <h3>{t("acq.plan.title")}</h3>
          <p>{t("acq.jq.planLine", { range: t("task.range", { from: plan.from, to: plan.to }) })}</p>
          <p>{t("acq.plan.daily", { state: plan.daily ? t("acq.daily.on", { hour: jquants.daily_hour_jst }) : t("acq.daily.off") })}</p>
          {plan.estimate && <p>{t("acq.jq.estimate", { requests: num(plan.estimate.requests), perMinute: num(plan.estimate.per_minute), time: duration(plan.estimate.minutes) })}</p>}
          <p>{t("acq.plan.confirmNote")}</p>
          {keyMissing && <p role="note">{unreadableNote()}</p>}
          <button disabled={busy} onClick={() => void run(async () => {
            const { task, set_aside } = await setupApi.confirm(plan.plan_id);
            setPlan(undefined);
            await changed();
            return t("acq.registered", { id: task.id }) + setAsideText(set_aside);
          })}>{t("acq.jq.start")}</button>
        </div>
      )}

      <h3>{t("acq.daily.title")}</h3>
      {jquants.daily.enabled
        ? <p>{t("acq.daily.onLine", { hour: jquants.daily_hour_jst })}{jquants.daily.start && t("acq.daily.startFrom", { start: jquants.daily.start })}</p>
        : <p>{t("acq.daily.offLine")}</p>}
      {lastRun && <p>{t("acq.daily.last", { day: lastRun.day, text: lastRunText(lastRun) })}</p>}
      {jquants.daily.enabled && <p>{t("acq.daily.compute", { hour: jquants.daily_compute_hour_jst, compute: computeText(jquants.daily.compute) })}</p>}
      {jquants.daily.enabled && (
        <button className="secondary" disabled={busy} onClick={() => void run(async () => {
          await setupApi.disableDaily();
          setDaily(false);
          await changed();
          return t("acq.daily.disabled");
        })}>{t("acq.daily.disable")}</button>
      )}

      <h3>{t("acq.history")}</h3>
      <TaskList tasks={tasks} label={t("acq.jq.name")} busy={busy}
        cancel={task => void run(async () => { await setupApi.cancel(task.id); await changed(); return t("acq.cancelled", { id: task.id }); })}
        resume={task => void run(async () => { const { task: resumed } = await setupApi.resume(task.id); await changed(); return t("acq.resumed", { id: resumed.id }); })} />
      <p role="status">{message}</p>
    </section>
  );
}
