import { jst, type Task } from "./api";
import { keyOf, t, useT, type MessageKey } from "./i18n";

/**
 * What a task's failure code means, briefly, and what to do before 再開 (data.md §取得).
 * The code stays next to the text so a log or a question can quote it.
 */
function failureOf(reason: string): { label: MessageKey; next: MessageKey; code?: string } {
  const http = /^(JQUANTS|BOJ|FRED)_HTTP_(\d+)$/.exec(reason);
  if (reason === "INTERRUPTED") return { label: keyOf("task.fail.interrupted.label"), next: keyOf("task.fail.interrupted.next") };
  if (reason === "WORKER_LOST") return { label: keyOf("task.fail.workerLost.label"), next: keyOf("task.fail.workerLost.next") };
  if (http?.[2] === "429") return { label: keyOf("task.fail.rate429.label"), next: keyOf("task.fail.rate429.next") };
  if (http?.[2] === "401" || http?.[2] === "403") return { label: keyOf("task.fail.auth.label"), next: keyOf("task.fail.auth.next") };
  if (http && http[2].startsWith("5")) return { label: keyOf("task.fail.server.label"), next: keyOf("task.fail.server.next") };
  if (http) return { label: keyOf("task.fail.http.label"), next: keyOf("task.fail.http.next"), code: http[2] };
  if (reason.endsWith("_NETWORK_ERROR")) return { label: keyOf("task.fail.network.label"), next: keyOf("task.fail.network.next") };
  if (reason.endsWith("_CREDENTIAL_MISSING")) return { label: keyOf("task.fail.credMissing.label"), next: keyOf("task.fail.credMissing.next") };
  if (reason.endsWith("_CREDENTIAL_NOT_PRIVATE")) return { label: keyOf("task.fail.credNotPrivate.label"), next: keyOf("task.fail.credNotPrivate.next") };
  if (reason === "SOURCE_RETIRED") return { label: keyOf("task.fail.retired.label"), next: keyOf("task.fail.retired.next") };
  if (reason === "JQUANTS_RATE_LIMIT_INVALID") return { label: keyOf("task.fail.rateInvalid.label"), next: keyOf("task.fail.rateInvalid.next") };
  if (reason === "JQUANTS_PERIOD_OUTSIDE_SUBSCRIPTION") return { label: keyOf("task.fail.outsideSub.label"), next: keyOf("task.fail.outsideSub.next") };
  if (reason === "JQUANTS_PERIOD_GAP") return { label: keyOf("task.fail.periodGap.label"), next: keyOf("task.fail.periodGap.next") };
  if (reason === "JQUANTS_DAILY_NOT_AVAILABLE") return { label: keyOf("task.fail.dailyNA.label"), next: keyOf("task.fail.dailyNA.next") };
  return { label: keyOf("task.fail.other.label"), next: keyOf("task.fail.other.next") };
}

const range = (from: string, to: string) => t("task.range", { from, to });

export function taskStatus(task?: Task): string {
  if (!task) return t("task.status.none");
  if (task.state === "FAILED" && task.reason) {
    const { label, code } = failureOf(task.reason);
    return task.reason === "INTERRUPTED" ? t("task.status.interrupted", { reason: task.reason }) : t("task.status.failed", { label: t(label, { code: code ?? "" }), reason: task.reason });
  }
  return t(({ QUEUED: keyOf("task.state.QUEUED"), RUNNING: keyOf("task.state.RUNNING"), COMPLETED: keyOf("task.state.COMPLETED"), FAILED: keyOf("task.state.FAILED") } as const)[task.state]);
}

/** Failures that a 再開 would meet again: the period, not the moment, is the cause. */
const notResumable = ["JQUANTS_PERIOD_OUTSIDE_SUBSCRIPTION", "JQUANTS_PERIOD_GAP"];

/** What a narrowed J-Quants task fetched, or the hole that stopped it. */
export function narrowedNote(task: Task): string | undefined {
  const narrowed = task.progress.narrowed;
  if (!narrowed) return undefined;
  if (narrowed.gap) return t("task.narrow.gap", { range: range(narrowed.gap.from, narrowed.gap.to), start: narrowed.from });
  return t(task.state === "COMPLETED" ? keyOf("task.narrow.done") : keyOf("task.narrow.doing"), { range: range(task.from, task.to), narrowed: range(narrowed.from, narrowed.to) });
}

/** For a failed task not yet resumed: what happened, how far it got and what 再開 does. */
function failureAdvice(task: Task): string {
  const { label, next, code } = failureOf(task.reason ?? "");
  const head = task.reason === "INTERRUPTED" ? t(next) : t("task.advice.head", { label: t(label, { code: code ?? "" }), next: t(next) });
  if (notResumable.includes(task.reason ?? "")) return head;
  const through = task.completed_through
    ? t("task.advice.through", { date: task.completed_through, to: task.to })
    : t("task.advice.none", { from: task.from });
  return `${head}${t("task.advice.join")}${through}`;
}

const origins = { CONFIRM: keyOf("task.origin.CONFIRM"), DAILY: keyOf("task.origin.DAILY"), RESUME: keyOf("task.origin.RESUME") } as const;

export function active(task: Task): boolean {
  return task.state === "QUEUED" || task.state === "RUNNING";
}

const sourceName = (source: Task["source"]) => source === "boj" ? t("task.source.boj") : source === "fred" ? "FRED" : "J-Quants";

/** What a running task waits for while a request answered 429 waits to be sent again. */
export function waitNote(task: Task): string | undefined {
  const wait = task.progress.rate_limit_wait;
  return wait && t("task.wait", { source: sourceName(task.source), seconds: wait.seconds, retry: wait.retry, retries: wait.retries });
}

/** A progress bar of a running task; without a known total it is indeterminate. */
export function TaskProgress({ task, label }: { task: Task; label: string }) {
  useT();
  const { done, total } = task.progress;
  const known = total > 0 && done >= 0 && done <= total;
  const note = waitNote(task);
  return (
    <div className="asset-progress">
      <progress aria-label={label} value={known ? done : undefined} max={known ? total : undefined} />
      <small>{known ? `${done} / ${total}` : t("task.progress.checking")}</small>
      {note && <small role="status" className="task-wait">{note}</small>}
    </div>
  );
}

/** The tasks of one source, newest first, with cancel and resume. */
export function TaskList({ tasks, label, busy, cancel, resume }: {
  tasks: Task[];
  label: string;
  busy: boolean;
  cancel: (task: Task) => void;
  resume: (task: Task) => void;
}) {
  useT();
  if (!tasks.length) return <p>{t("task.list.empty")}</p>;
  return (
    <ul className="task-list" aria-label={t("task.list.label", { label })}>
      {tasks.map(task => (
        <li key={task.id}>
          <strong>#{task.id} {taskStatus(task)}</strong>
          <small>{t(origins[task.origin])} · {range(task.from, task.to)}{task.finished_at ? t("task.list.finished", { at: jst(task.finished_at) }) : ""}</small>
          {task.state === "RUNNING" && <TaskProgress task={task} label={t("task.list.progressOf", { id: task.id })} />}
          {narrowedNote(task) && <small>{narrowedNote(task)}</small>}
          {task.cancel_requested && task.state === "RUNNING" && <small>{t("task.cancelRequested")}</small>}
          {task.resumed_by !== undefined && <small>{t("task.resumedBy", { id: task.resumed_by })}</small>}
          {active(task) && !task.cancel_requested && (
            <button className="secondary" disabled={busy} onClick={() => cancel(task)}>{t("task.cancel", { id: task.id })}</button>
          )}
          {task.state === "FAILED" && task.resumed_by === undefined && task.retry_at && <small>{t("task.retry", { at: jst(task.retry_at), n: (task.attempt ?? 0) + 1 })}</small>}
          {task.state === "FAILED" && task.resumed_by === undefined && <small>{failureAdvice(task)}</small>}
          {task.state === "FAILED" && task.resumed_by === undefined && !notResumable.includes(task.reason ?? "") && (
            <button className="secondary" disabled={busy} onClick={() => resume(task)}>{t("task.resume", { id: task.id })}</button>
          )}
        </li>
      ))}
    </ul>
  );
}
