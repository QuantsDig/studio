// What the open screen tells an AI it holds, and how the screen tools are put on it (first made for the screen's own AI column,
// design 2026-11-24-ai-side-column 2b, which was taken out 2026-12-19, 旧番号 1448): a browser's AI reaches them through WebMCP (webMcp.ts).
import { useEffect, useRef } from "react";
import { navigate } from "./nav";
import { fitView } from "./screenView";
import type { ScreenActionName } from "./screenActionNames";

/** A trial's period (days, as the screen's inputs hold them) and, when written, its slippage. */
export type TrialConditions = { from: string; to: string; slippage_bps?: number; initial_cash?: number; max_positions?: number | null };
/** A request from the AI to run the trial once with these conditions; a new `n` asks again. */
export type TrialAsk = TrialConditions & { n: number };

/** One argument of an action, as the Service checks it (runtime.md 1.4 段2). */
export type ScreenActionArg = {
  type: "string" | "number" | "integer" | "boolean"; required?: boolean; enum?: string[]; min?: number; max?: number; max_chars?: number; about?: string;
};
/**
 * One thing the AI may do on the open screen (design 2026-12-09-ai-page-aware 2.2): its name (one of the table in screenActions.json),
 * a line of what it does, its arguments, and how the screen does it. `run` answers an error line when it cannot;
 * `settled`, when given, is asked until it is true (the screen shows the action's outcome, e.g. a trial's figures) before the screen
 * is read for the answer. Only what is shown and unsaved drafts change: nothing here saves, orders or deletes.
 */
export type ScreenAction = {
  /** One of the table's names (screenActions.json): a name the Service does not take fails the type check. */
  name: ScreenActionName; about: string; args?: Record<string, ScreenActionArg>;
  run: (args: Record<string, unknown>) => string | void;
  settled?: () => boolean;
  /** Why the action did not start, once the screen has taken it (a condition the screen still lacks): answered at once, not waited for. */
  refused?: () => string | undefined;
};

/** What a screen offers the AI. Only the screen that is open registers one. */
export type ScreenHandle = {
  /** The kind of screen, in a word the AI reads (`strategy_edit`, `strategy`). */
  kind: string;
  /** The script on the screen (the text, not values). */
  script?: string;
  /** The trial's conditions as the screen holds them. */
  trial?: Record<string, unknown>;
  /** What the screen shows now, figures included (its result, the rows of its table, the last bars of its chart): screenView.ts fits it. */
  view?: Record<string, unknown> | (() => Record<string, unknown> | undefined);
  /** Puts a script in the editor (a draft: nothing is saved). Absent where the script cannot be edited. */
  editScript?: (script: string) => void;
  /** Fills the editor's name and description (a draft: nothing is saved). */
  editNaming?: (naming: { name?: string; description?: string }) => void;
  /** Opens the save's confirmation on the screen (saved only when the person confirms it there); answers why not when it cannot. */
  askSave?: () => string | void;
  /** Fills the trial's conditions and runs it. */
  runTrial?: (conditions: TrialConditions) => void;
  /** Whether the screen has finished loading (a script arriving earlier waits for it). */
  ready?: boolean;
  /** Whether a trial run by `runTrial` shows its outcome in `view.result` (then `run_trial` is offered, and waits for it). */
  trialInView?: boolean;
  /** Whether `runTrial` also takes the initial cash and the holding limit (a Japanese-stock trial): `run_trial` then offers them. */
  trialCash?: boolean;
  /** Why the trial cannot run now (未設定: 保有上限, a period out of the data): `run_trial` answers it at once rather than waiting. */
  trialBlocked?: string;
  /** What the AI may do on this screen besides the above (runtime.md 1.4 段2). `run_trial` is added for a screen with `runTrial` and `trialInView`. */
  actions?: ScreenAction[];
};

/** The state sent with a turn (the Service's `screen`): limits as the Service checks them. */
export type ScreenState = {
  kind: string; path: string; script?: string; trial?: Record<string, unknown>; view?: Record<string, unknown>;
  actions?: { name: string; about: string; args?: Record<string, ScreenActionArg> }[];
};

/** What the screen did for one call: the line shown above it and, when it can be taken back, how. */
export type ScreenChange = { text: string; undo?: () => void };

let current: { handle: ScreenHandle } | undefined;
/** Which screen has its handle up now (an opaque token: compared, never read; none when no screen has). webMcp.ts waits on it. */
export function screenToken(): object | undefined { return current; }
/** The open screen's handle, for the browser's tools (webMcp.ts): its drafts' setters and its save's confirmation. */
export function screenHandle(): ScreenHandle | undefined { return current?.handle; }
/** The kind of the screen whose handle is up now. */
export function screenKind(): string | undefined { return current?.handle.kind; }
// Who wants to know when the open screen or the actions it offers change (webMcp.ts registers the actions as the browser's tools).
const watchers = new Set<() => void>();
let offeredKey = "";
function told() {
  if (!watchers.size) return;
  const key = JSON.stringify(actionsOf(current?.handle).map(({ name, about, args }) => [name, about, args ?? null]));
  if (key === offeredKey) return;
  offeredKey = key;
  for (const w of watchers) w();
}
/** Calls `w` when the actions the open screen offers change; answers how to stop. */
export function watchScreen(w: () => void): () => void { watchers.add(w); offeredKey = ""; told(); return () => { watchers.delete(w); }; }
// A script the AI wrote while no editor was open: a new Strategy's editor opens and takes it once it is ready.
let waiting: { script: string; note: string; done: (change: ScreenChange) => void } | undefined;

function takeWaiting() {
  const h = current?.handle;
  if (!waiting || !h?.editScript || !h.ready) return;
  const { script, note, done } = waiting;
  waiting = undefined;
  done(editOn(h, script, note));
}

function editOn(h: ScreenHandle, script: string, note: string): ScreenChange {
  const before = h.script ?? "";
  const holder = current;
  h.editScript!(script);
  return {
    text: `AIがスクリプトを書き換えました（${note}）。保存はしていません。`,
    // Taken back only while the same editor is open (after leaving it, there is nothing on the screen to put back).
    undo: () => { if (current === holder) current!.handle.editScript?.(before); },
  };
}

/** Registers the open screen's handle (none: this screen offers nothing); its latest values are read at each turn. */
export function useScreenHandle(handle: ScreenHandle | undefined): void {
  const holder = useRef<{ handle: ScreenHandle }>({ handle: handle ?? { kind: "other" } });
  if (handle) holder.current.handle = handle;
  const on = Boolean(handle);
  useEffect(() => {
    if (!on) return;
    current = holder.current;
    told();
    return () => { if (current === holder.current) { current = undefined; told(); } };
  }, [on]);
  // The actions follow the screen's state (a chart's frames, a trial once the Strategy is read): told only when they change.
  useEffect(() => { if (on && current === holder.current) told(); });
  useEffect(() => { if (on) takeWaiting(); }, [on, handle?.ready, Boolean(handle?.editScript)]);
}

/** What the screens show is the synthetic data of the install (App.tsx sets it): the AI is told with every screen. */
let syntheticData = false;
export const SYNTHETIC_DATA_IS = "合成データ(作った値。実在の相場・銘柄・成績ではない)";
export function setSyntheticData(on: boolean): void { syntheticData = on; }

const kept = (s: string | undefined, n: number) => s !== undefined && s.length <= n ? s : undefined;

/** The open screen's state for the turn. A script over the Service's limit is left out rather than cut. */
export function screenState(path: string): ScreenState {
  const h = current?.handle;
  const state: ScreenState = { kind: h?.kind ?? "other", path: path.slice(0, 300) };
  const script = kept(h?.script, 40_000);
  if (script !== undefined) state.script = script;
  if (h?.trial && new TextEncoder().encode(JSON.stringify(h.trial)).length <= 4_000) state.trial = h.trial;
  // Read when a question is sent (a chart redraws on every quote and drag: its view is made only now).
  const view = fitView(viewOf(h));
  // On the synthetic data of the install, every screen says so first (the synthetic data is never spoken of as a real market's).
  if (syntheticData) state.view = { data_is: SYNTHETIC_DATA_IS, ...(view ?? {}) };
  else if (view) state.view = view;
  const offered = actionsOf(h).map(({ name, about, args }) => args ? { name, about, args } : { name, about });
  // The Service's limits (32, 8,000 bytes): what is over is left out rather than refused with the whole state.
  const fits: typeof offered = [];
  for (const a of offered.slice(0, 32)) if (JSON.stringify([...fits, a]).length <= 8_000) fits.push(a);
  if (fits.length) state.actions = fits;
  return state;
}

/** The actions the open screen offers now (name, what it does, its arguments), as the AI is told them. */
export function screenActions(): { name: string; about: string; args?: Record<string, ScreenActionArg> }[] {
  return actionsOf(current?.handle).map(({ name, about, args }) => args ? { name, about, args } : { name, about });
}

const viewOf = (h: ScreenHandle | undefined) => typeof h?.view === "function" ? h.view() : h?.view;

/** The trial's result as the view shows it, to see a run finish (a new `ran_at`, figures or an error). */
const resultOf = (h: ScreenHandle | undefined) => JSON.stringify(viewOf(h)?.result ?? null);

/** The actions of a screen: its own, and `run_trial` where it runs a trial (the period and slippage, as screen_trial took them). */
function actionsOf(h: ScreenHandle | undefined): ScreenAction[] {
  if (!h) return [];
  const own = h.actions ?? [];
  if (!h.runTrial || !h.trialInView || own.some(a => a.name === "run_trial")) return own;
  let before = "", same = false;
  const runTrial: ScreenAction = {
    name: "run_trial",
    about: h.trialCash
      ? "画面の試算の期間(と滑り・初期資金・保有上限)を入れて流し、結果を待つ。書かなかった条件は画面のまま。保存はしない"
      : "画面の試算の期間(と滑り)を入れて流し、結果を待つ。ほかの条件は画面のまま。保存はしない",
    args: {
      from: { type: "string", required: true, max_chars: 10, about: "YYYY-MM-DD" },
      to: { type: "string", required: true, max_chars: 10, about: "YYYY-MM-DD" },
      slippage_bps: { type: "number", min: 0, max: 1000, about: "片道の滑り(bps)。書かなければ画面のまま" },
      ...(h.trialCash ? {
        initial_cash: { type: "integer", min: 1, max: 1e12, about: "初期資金(円)。書かなければ画面のまま" },
        max_positions: { type: "integer", min: 0, max: 10_000, about: "保有上限(同時に持つ銘柄の数)。0 は上限なし。書かなければ画面のまま" },
      } as Record<string, ScreenActionArg> : {}),
    },
    run: args => {
      const from = text(args.from), to = text(args.to);
      if (!from || !/^\d{4}-\d{2}-\d{2}$/.test(from) || !to || !/^\d{4}-\d{2}-\d{2}$/.test(to) || from > to) return "from と to は YYYY-MM-DD で from ≤ to";
      const slippage = typeof args.slippage_bps === "number" ? args.slippage_bps : undefined;
      const cash = h.trialCash && typeof args.initial_cash === "number" ? args.initial_cash : undefined;
      const held = h.trialCash && typeof args.max_positions === "number" ? args.max_positions : undefined;
      if (cash !== undefined && !(Number.isInteger(cash) && cash >= 1)) return "initial_cash は1以上の整数(円)";
      if (held !== undefined && !(Number.isInteger(held) && held >= 0)) return "max_positions は0以上の整数(0 は上限なし)";
      // The same period already on the screen, unchanged since: not run again (each run is counted as tried, qql/tried.jsonl).
      const shown = viewOf(current?.handle)?.result as { from?: string; to?: string; stale?: boolean } | undefined;
      same = slippage === undefined && cash === undefined && held === undefined && shown?.from === from && shown?.to === to && shown?.stale === false;
      if (same) return;
      before = resultOf(current?.handle);
      // The handle of now: the screen may have rendered since the action was looked up (it waited for a reading).
      (current?.handle ?? h).runTrial!({ from, to, ...(slippage === undefined ? {} : { slippage_bps: slippage }), ...(cash === undefined ? {} : { initial_cash: cash }),
        ...(held === undefined ? {} : { max_positions: held === 0 ? null : held }) });
    },
    // The view's result changes when the run ends (its figures, or the result's absence for a run that failed).
    settled: () => same || resultOf(current?.handle) !== before,
    // A trial the screen cannot start (production 2026-12-15: 未設定: 保有上限, and the AI was told it was still running after 25 s).
    refused: () => same ? undefined : current?.handle?.trialBlocked,
  };
  return [...own, runTrial];
}

/** Whether a reason a screen gives is only that it is still reading its script (it goes once the check answers). */
export const stillReading = (why: string | undefined) => why !== undefined && /を確認しています/.test(why);

/** How long an action waits at most for the screen to finish reading its script before it starts. */
const READ_WAIT_MS = 10_000;

/** How long a screen takes for an action at most before it answers with what it shows (the Service waits 30 s). */
export const ACTION_WAIT_MS = 25_000;
/** How long an action with an outcome waits before first asking whether it is there (the screen's effects start their reads). */
const SETTLE_START_MS = 250;

/** One action the AI asked for, as the turn's stream gives it. */
export type ActionAsk = { ticket: string; action: string; args: Record<string, unknown> };
/** The answer the screen sends back: the screen after the action, or why it could not. */
export type ActionAnswer = { ticket: string; screen: ScreenState } | { ticket: string; error: string };

const nextFrame = () => new Promise<void>(r => setTimeout(r, 0));

/**
 * Does one action on the open screen and answers what it shows afterwards (runtime.md 1.4 段2). An action still running after
 * ACTION_WAIT_MS (a long trial) answers the screen as it is then, its view saying the outcome is not there yet.
 */
export async function runScreenAction(ask: ActionAsk, path: () => string, wait = ACTION_WAIT_MS): Promise<ActionAnswer> {
  const h = current?.handle;
  const action = actionsOf(h).find(a => a.name === ask.action);
  if (!action) return { ticket: ask.ticket, error: `この画面には ${ask.action} がありません(画面が移った)` };
  // A screen still reading the script it was just given would drop the run (its button waits for the check): the action
  // starts once the check has answered (【ペルソナ】 旧番号 367: a run_trial right after edit_script did not start).
  for (const waitFrom = Date.now(); stillReading(action.refused?.()) && Date.now() - waitFrom < Math.min(READ_WAIT_MS, wait);) {
    await new Promise(r => setTimeout(r, 50));
  }
  let refused: string | void;
  try { refused = action.run(ask.args ?? {}); } catch (e) { refused = e instanceof Error ? e.message : String(e); }
  if (refused) return { ticket: ask.ticket, error: refused.slice(0, 300) };
  const started = Date.now();
  // A render first (the action sets the screen's state), and for an action with an outcome to wait for, the screen's effects
  // (a chart asks for its bars after 150 ms of rest), then the outcome as the screen says it.
  await nextFrame();
  if (action.settled) await new Promise(r => setTimeout(r, Math.min(SETTLE_START_MS, wait)));
  let done = !action.settled || action.settled();
  const notStarted = () => {
    const why = done ? undefined : action.refused?.();
    // The screen still reading the script it was just given (「式を確認しています…」) is a wait, not a refusal (【ペルソナ】 旧番号 367).
    if (stillReading(why)) return undefined;
    return why ? { ticket: ask.ticket, error: `${ask.action} は始まっていない: ${why}`.slice(0, 300) } : undefined;
  };
  let refusal = notStarted();
  while (!done && !refusal && Date.now() - started < wait) {
    await new Promise(r => setTimeout(r, Math.min(100, Math.max(1, wait - (Date.now() - started)))));
    done = action.settled!();
    refusal = notStarted();
  }
  if (refusal) return refusal;
  await nextFrame();
  const screen = screenState(path());
  if (!done) screen.view = { ...(screen.view ?? {}), action_running: `${ask.action} はまだ終わっていない(${Math.round(wait / 1000)}秒で返した)。結果は終われば画面に出て、次の発言で届く` };
  return { ticket: ask.ticket, screen };
}

const text = (value: unknown) => typeof value === "string" ? value : undefined;

/**
 * Puts one accepted call on the screen. `done` receives what changed (for screen_edit_script with no editor open,
 * once the new Strategy's editor has opened and taken the script). Nothing here saves, deletes, starts or orders.
 */
export function applyScreenTool(name: string, input: unknown, done: (change: ScreenChange) => void): void {
  const args = (input && typeof input === "object" ? input : {}) as Record<string, unknown>;
  const h = current?.handle;
  if (name === "screen_edit_script") {
    const script = text(args.script);
    const note = (text(args.note) ?? "").trim();
    if (script === undefined) return;
    if (h?.editScript && h.ready) { done(editOn(h, script, note)); return; }
    waiting = { script, note, done };
    if (h?.editScript) return; // the editor is still loading
    navigate("/strategies/new");
    // Staying (the reader kept an unsaved edit on this screen): the script is not kept for a later editor.
    if (location.pathname !== "/strategies/new") { waiting = undefined; done({ text: "AIがスクリプトを書きましたが、この画面に残る変更があるため、新しいStrategyの画面を開きませんでした。" }); }
    return;
  }
  if (name === "screen_open") {
    const path = text(args.path);
    if (!path) return;
    navigate(path);
    if (location.pathname === path.split(/[?#]/)[0]) done({ text: `AIが画面を移しました（${path}）。` });
    return;
  }
  if (name === "screen_trial") {
    const from = text(args.from), to = text(args.to);
    if (!from || !to) return;
    const slippage = typeof args.slippage_bps === "number" ? args.slippage_bps : undefined;
    if (!h?.runTrial) { done({ text: "AIが試算を頼みましたが、この画面には試算がありません。" }); return; }
    h.runTrial({ from, to, ...(slippage === undefined ? {} : { slippage_bps: slippage }) });
    done({ text: `AIが試算を流しました（${from}〜${to}${slippage === undefined ? "" : `・slippage ${slippage} bps`}）。` });
  }
}

/** For the tests: forgets the open screen and a waiting script. */
export function resetScreenBridge(): void { current = undefined; waiting = undefined; offeredKey = ""; }
