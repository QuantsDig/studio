import { useEffect, useState } from "react";
import { setupApi, jst, type Daily, type Plan, type Snapshot, type Task } from "./api";
import { unreadableNote, setAsideText, useAction } from "./AcquisitionPanel";
import { TaskList } from "./Tasks";
import { keyOf, t, useT } from "./i18n";
import { tn } from "./i18n/nodes";

/** The first day of the 日本銀行 series FXERD04. */
const USDJPY_START = "1998-01-05";

/** The 日本銀行 USD/JPY rate: the connection check, and plan → Confirm of a period. No key. */
export default function BojAcquisitionPanel({ boj, daily, tasks, changed, keyMissing }: {
  boj: Snapshot["boj"];
  /** The data held is sealed with a key that is not on this machine. */
  keyMissing?: boolean;
  daily: Daily;
  tasks: Task[];
  changed: () => Promise<void>;
}) {
  useT();
  const connection = boj.connection;
  const verified = connection?.ok ? connection : undefined;
  const [from, setFrom] = useState(daily.start ?? USDJPY_START);
  const [to, setTo] = useState(verified?.latest ?? "");
  const [plan, setPlan] = useState<Plan>();
  const [busy, message, run] = useAction();
  const lastBoj = daily.last_run?.boj;
  useEffect(() => {
    setTo(verified?.latest ?? "");
    setPlan(undefined);
  }, [connection?.checked_at]);
  return (
    <section aria-label={t("boj.aria")}>
      <h2>{t("boj.title")}</h2>
      <p>{t("boj.intro")}{tn("boj.read", { usdjpy: <code>usdjpy</code>, import: <code>import boj.fx.usdjpy as fx</code>, rate: <code>fx.rate</code> })}</p>

      <button disabled={busy} onClick={() => void run(async () => {
        const result = await setupApi.checkBoj();
        await changed();
        return result.ok ? t("boj.checked") : "";
      })}>{t("boj.check")}</button>
      {verified
        ? <p>{t("boj.connected", { latest: verified.latest, at: jst(verified.checked_at) })}</p>
        : connection && !connection.ok
          ? <p role="alert">{t("acq.jq.cannot", { error: connection.error })}</p>
          : <p>{t("boj.checkFirst")}</p>}

      <fieldset disabled={busy || !verified} onChange={() => setPlan(undefined)}>
        <label className="setup-option">{t("acq.from")}<input type="date" value={from} onChange={e => setFrom(e.target.value)} /></label>
        <label className="setup-option">{t("acq.to")}<input type="date" value={to} onChange={e => setTo(e.target.value)} /></label>
      </fieldset>
      <button disabled={busy || !verified || !from || !to} onClick={() => void run(async () => {
        setPlan(await setupApi.plan({ source: "boj", from, to, daily: false }));
        return "";
      })}>{t("boj.plan")}</button>
      {plan && (
        <div role="group" aria-label={t("boj.plan.aria")}>
          <h3>{t("acq.plan.title")}</h3>
          <p>{t("boj.planLine", { range: t("task.range", { from: plan.from, to: plan.to }) })}</p>
          <p>{t("acq.plan.confirmNote")}</p>
          {keyMissing && <p role="note">{unreadableNote()}</p>}
          <button disabled={busy} onClick={() => void run(async () => {
            const { task, set_aside } = await setupApi.confirm(plan.plan_id);
            setPlan(undefined);
            await changed();
            return t("acq.registered", { id: task.id }) + setAsideText(set_aside);
          })}>{t("boj.start")}</button>
        </div>
      )}

      <h3>{t("acq.daily.title")}</h3>
      <p>{t(daily.enabled ? keyOf("boj.daily.on") : keyOf("boj.daily.off"))}</p>
      {lastBoj && <p>{t("acq.daily.last", { day: daily.last_run!.day, text: bojRunText(lastBoj) })}</p>}

      <h3>{t("acq.history")}</h3>
      <TaskList tasks={tasks} label="USD/JPY" busy={busy}
        cancel={task => void run(async () => { await setupApi.cancel(task.id); await changed(); return t("acq.cancelled", { id: task.id }); })}
        resume={task => void run(async () => { const { task: resumed } = await setupApi.resume(task.id); await changed(); return t("acq.resumed", { id: resumed.id }); })} />
      <p role="status">{message}</p>
    </section>
  );
}

/** One line for the 日本銀行 part of a daily run. */
function bojRunText(run: { outcome: string; task?: number }): string {
  switch (run.outcome) {
    case "QUEUED": return t("acq.run.queued", { task: run.task ?? "" });
    case "UP_TO_DATE": return t("acq.run.upToDate");
    case "BOJ_TASK_ACTIVE": return t("boj.run.inactive");
    default: return t("acq.run.failed", { outcome: run.outcome });
  }
}
