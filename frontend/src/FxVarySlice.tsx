import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError, qqlApi } from "./api";
import { sliceQuery, varyRuns, type VaryRuns } from "./fxVaryLogic";
import { FxVaryTerrain, labelsOf } from "./FxVaryTerrain";
import { valueText, type NameInfo, type SearchAnswer } from "./FxVaryFindings";
import { t, useLang } from "./i18n";
import { runsText } from "./varyText";

const num = (v: unknown) => typeof v === "number" && Number.isFinite(v) ? v : null;

/** The search's names, widest effect first (effects.names: name, width, …). */
export function namesByEffect(answer: SearchAnswer): string[] {
  const table = answer.effects?.names;
  if (!table) return [];
  const w = table.columns.indexOf("width"), n = table.columns.indexOf("name");
  return [...table.rows].sort((a, b) => (num(b[w]) ?? -Infinity) - (num(a[w]) ?? -Infinity)).map(r => String(r[n]));
}

/** The values the other names are held at: the first place's run (none without places: the largest alone is no answer). */
export function heldValues(answer: SearchAnswer, data: VaryRuns): Record<string, number> | undefined {
  const places = answer.narrow?.places;
  const first = places?.rows[0];
  const seq = first ? Number(first[places!.columns.indexOf("run")]) : undefined;
  const run = seq !== undefined ? data.runs.find(r => r.seq === seq) : undefined;
  return run ? Object.fromEntries(data.names.map((n, k) => [n, run.values[k]])) : undefined;
}

/**
 * The terrain of a search (user 12-05, AI Edge's): the two names that tell most on a grid, the other names
 * held at the first place's values, run once more on the period searched (on a press) and drawn as the terrain (3D), with the run picked beside it.
 * The points scattered cannot make a surface (no two share a value); this is a real slice, not a surface guessed between points.
 */
export function FxVarySlice({ written, answer, data, pair, infos, auto = true, kept = true }: {
  written: Record<string, unknown>; answer: SearchAnswer; data: VaryRuns; pair: string; infos: Record<string, NameInfo & { text?: string }>;
  /** Run it at once (right after a search); else on a press (a result page opened again runs nothing by itself). */
  auto?: boolean;
  /** Whether its runs are kept (counted in the runs tried): not on the made-up pair. */
  kept?: boolean;
}) {
  useLang();
  const [asked, setAsked] = useState(auto);
  const order = useMemo(() => namesByEffect(answer).filter(n => data.names.includes(n)), [answer, data.names]);
  const held = useMemo(() => heldValues(answer, data), [answer, data]);
  const [axes, setAxes] = useState<[string, string] | undefined>(order.length >= 2 ? [order[0], order[1]] : undefined);
  const planned = useMemo(() => axes && held ? sliceQuery(written, axes, held) : undefined, [written, axes, held]);
  const query = asked ? planned : undefined;
  const [run, setRun] = useState<{ columns: string[]; rows: unknown[][]; total: number; done: boolean; error?: string }>();
  const job = useRef<string | number | undefined>(undefined);
  useEffect(() => {
    if (!query) return;
    const ask = new AbortController();
    let done = false;
    setRun(undefined);
    qqlApi.runVaryStream(query, line => {
      if (line.type === "start") { job.current = line.job ?? undefined; setRun({ columns: line.columns, rows: [], total: line.total_runs, done: false }); }
      else if (line.type === "rows") setRun(r => r && { ...r, rows: [...r.rows, ...line.rows] });
    }, ask.signal).then(() => { done = true; setRun(r => r && { ...r, done: true }); }, e => {
      done = true;
      if (e instanceof DOMException && e.name === "AbortError") return;
      setRun(r => ({ columns: r?.columns ?? [], rows: r?.rows ?? [], total: r?.total ?? 0, done: true, error: e instanceof ApiError ? e.message : String(e) }));
    });
    return () => {
      ask.abort();
      // Left before it ended (another pair of names, or the screen closed): the Service's run is stopped too.
      if (!done && job.current !== undefined) qqlApi.cancelJob(job.current).catch(() => undefined);
    };
  }, [query]);
  const sliced = useMemo(() => run && run.rows.length ? varyRuns({ columns: run.columns, rows: run.rows }) : undefined, [run]);
  if (!axes || !held || !planned) return null;
  const label = (n: string) => infos[n]?.label ?? n;
  const others = order.filter(n => !axes.includes(n));
  const values = (planned.vary as { values: number[] }[]).map(v => v.values);
  if (!query) return <section className="fx-vary-slice" aria-label={t("vslice.aria")}>
    {/* Run on a press only (12-05): a slice run by itself after every search would count in the runs tried before. */}
    <button type="button" className="fx-vary-slice-open" onClick={() => setAsked(true)}>{t("vslice.draw")}</button>
    <p className="muted">{t("vslice.ask", { a: label(axes[0]), b: label(axes[1]), runs: runsText(values[0].length * values[1].length), kept: kept ? t("vslice.kept") : "" })}</p>
  </section>;
  return <section className="fx-vary-slice" aria-label={t("vslice.aria")}>
    <h4>{t("vslice.title", { a: label(axes[0]), b: label(axes[1]) })}</h4>
    <p className="muted">{t("vslice.running", { a: values[0].length, b: values[1].length, others: others.length > 0 ? t("vslice.others") : "" })}</p>
    {others.length > 0 && <div className="fx-vary-held">{others.map(n => <button key={n} type="button" className="secondary" aria-label={t("vslice.swap.aria", { name: label(n), value: valueText(infos[n], held[n]) })} onClick={() => setAxes([axes[0], n])}>
      {label(n)} {valueText(infos[n], held[n])}<span className="muted">{t("vslice.swap")}</span></button>)}</div>}
    {run?.error && <p role="alert">{run.error}</p>}
    {!sliced ? !run?.error && <p role="status">{t("vslice.wait")}</p>
      : <FxVaryTerrain key={axes.join("|")} data={sliced} total={run!.total} live={!run!.done} axes={values} query={run!.done ? query : undefined} pair={pair} labels={labelsOf(infos)} />}
  </section>;
}
