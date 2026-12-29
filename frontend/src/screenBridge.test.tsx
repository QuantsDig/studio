import { render } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SYNTHETIC_DATA_IS, resetScreenBridge, runScreenAction, screenState, setSyntheticData, useScreenHandle, type TrialConditions } from "./screenBridge";

beforeEach(() => { sessionStorage.clear(); localStorage.clear(); resetScreenBridge(); });
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });


/** A stand-in for a screen whose trial shows its result in the view after a while. */
function Trial({ ms, frames }: { ms: number; frames: string[] }) {
  const [result, setResult] = useState<{ from: string; to: string; stale: boolean; ran_at: string }>();
  const [frame, setFrame] = useState("m1");
  useScreenHandle({ kind: "strategy", view: { frame, result }, trialInView: true, ready: true,
    runTrial: c => { setTimeout(() => setResult({ from: c.from, to: c.to, stale: false, ran_at: String(Date.now()) }), ms); },
    actions: [{ name: "set_frame", about: "足を変える", args: { frame: { type: "string", required: true, enum: ["m1", "h1"] } },
      run: a => { if (a.frame === "d1") return "frame は m1・h1"; frames.push(String(a.frame)); setFrame(String(a.frame)); } }] });
  return null;
}

it("offers the screen's actions with the state, and answers an action with the screen after it", async () => {
  const frames: string[] = [];
  render(<Trial ms={20} frames={frames} />);
  const state = screenState("/strategies/s1");
  expect(state.actions?.map(a => a.name)).toEqual(["set_frame", "run_trial"]);
  expect(JSON.stringify(state.actions)).not.toContain("\"run\":");
  const answer = await runScreenAction({ ticket: "t1", action: "set_frame", args: { frame: "h1" } }, () => "/strategies/s1");
  expect(frames).toEqual(["h1"]);
  expect(answer).toMatchObject({ ticket: "t1", screen: { kind: "strategy", path: "/strategies/s1", view: { frame: "h1" } } });
  expect(await runScreenAction({ ticket: "t2", action: "set_frame", args: { frame: "d1" } }, () => "/")).toEqual({ ticket: "t2", error: "frame は m1・h1" });
  expect(await runScreenAction({ ticket: "t3", action: "open_version", args: {} }, () => "/")).toMatchObject({ ticket: "t3", error: expect.stringContaining("open_version") });
});

it("waits for the trial's result, does not run the same period again, and answers a long one as still running", async () => {
  render(<Trial ms={50} frames={[]} />);
  const ran = await runScreenAction({ ticket: "a", action: "run_trial", args: { from: "2025-01-01", to: "2025-06-30" } }, () => "/s");
  expect(ran).toMatchObject({ screen: { view: { result: { from: "2025-01-01", to: "2025-06-30" } } } });
  const first = (ran as unknown as { screen: { view: { result: { ran_at: string } } } }).screen.view.result.ran_at;
  const again = await runScreenAction({ ticket: "b", action: "run_trial", args: { from: "2025-01-01", to: "2025-06-30" } }, () => "/s");
  expect((again as unknown as { screen: { view: { result: { ran_at: string } } } }).screen.view.result.ran_at).toBe(first);
  const long = await runScreenAction({ ticket: "c", action: "run_trial", args: { from: "2024-01-01", to: "2024-12-31" } }, () => "/s", 10);
  expect(long).toMatchObject({ screen: { view: { action_running: expect.stringContaining("run_trial はまだ終わっていない") } } });
  expect(await runScreenAction({ ticket: "d", action: "run_trial", args: { from: "2025-13", to: "x" } }, () => "/s")).toMatchObject({ error: expect.stringContaining("YYYY-MM-DD") });
});

/** A Japanese-stock trial that takes the initial cash and the holding limit too (12-13 ベータの確認 行17). */
function CashTrial({ asked }: { asked: TrialConditions[] }) {
  const [result, setResult] = useState<{ from: string; to: string; stale: boolean; ran_at: string }>();
  useScreenHandle({ kind: "strategy", view: { result }, trialInView: true, trialCash: true, ready: true,
    runTrial: c => { asked.push(c); setTimeout(() => setResult({ from: c.from, to: c.to, stale: false, ran_at: String(Date.now()) }), 5); } });
  return null;
}

it("offers the initial cash and the holding limit on a screen whose trial takes them, and runs the same period again with them", async () => {
  const asked: TrialConditions[] = [];
  render(<CashTrial asked={asked} />);
  const run = screenState("/strategies/s1").actions?.find(a => a.name === "run_trial");
  expect(Object.keys(run?.args ?? {})).toEqual(["from", "to", "slippage_bps", "initial_cash", "max_positions"]);
  await runScreenAction({ ticket: "a", action: "run_trial", args: { from: "2025-01-01", to: "2025-06-30" } }, () => "/s");
  await runScreenAction({ ticket: "b", action: "run_trial", args: { from: "2025-01-01", to: "2025-06-30", initial_cash: 3_000_000, max_positions: 0 } }, () => "/s");
  expect(asked).toEqual([{ from: "2025-01-01", to: "2025-06-30" }, { from: "2025-01-01", to: "2025-06-30", initial_cash: 3_000_000, max_positions: null }]);
  expect(await runScreenAction({ ticket: "c", action: "run_trial", args: { from: "2025-01-01", to: "2025-06-30", initial_cash: 0.5 } }, () => "/s")).toMatchObject({ error: expect.stringContaining("initial_cash") });
});

/** A trial whose screen lacks a condition (the holding limit) until the AI's call brings it (production 2026-12-15). */
function LackingTrial({ asked }: { asked: TrialConditions[] }) {
  const [held, setHeld] = useState<number | null>();
  const [result, setResult] = useState<{ from: string; to: string; stale: boolean; ran_at: string }>();
  useScreenHandle({ kind: "strategy", view: { result }, trialInView: true, trialCash: true, ready: true,
    trialBlocked: held === undefined ? "未設定: 保有上限" : undefined,
    runTrial: c => {
      asked.push(c);
      if (c.max_positions !== undefined) setHeld(c.max_positions);
      if (c.max_positions !== undefined || held !== undefined) setTimeout(() => setResult({ from: c.from, to: c.to, stale: false, ran_at: String(Date.now()) }), 5);
    } });
  return null;
}

it("answers at once that a trial the screen cannot start did not start, and runs it once the call brings what was missing", async () => {
  const asked: TrialConditions[] = [];
  render(<LackingTrial asked={asked} />);
  const at = Date.now();
  const refused = await runScreenAction({ ticket: "a", action: "run_trial", args: { from: "2025-01-01", to: "2025-06-30" } }, () => "/s");
  expect(refused).toEqual({ ticket: "a", error: "run_trial は始まっていない: 未設定: 保有上限" });
  expect(Date.now() - at).toBeLessThan(5_000);
  const ran = await runScreenAction({ ticket: "b", action: "run_trial", args: { from: "2025-01-01", to: "2025-06-30", max_positions: 5 } }, () => "/s");
  expect(ran).toMatchObject({ screen: { view: { result: { from: "2025-01-01" } } } });
  expect(asked).toHaveLength(2);
});

it("does not offer the initial cash where the trial does not take it", () => {
  render(<Trial ms={5} frames={[]} />);
  const run = screenState("/s").actions?.find(a => a.name === "run_trial");
  expect(Object.keys(run?.args ?? {})).toEqual(["from", "to", "slippage_bps"]);
});

it("tells the AI with every screen that the data is synthetic while the screens read the install's synthetic data", () => {
  setSyntheticData(true);
  try {
    expect(screenState("/report")).toEqual({ kind: "other", path: "/report", view: { data_is: SYNTHETIC_DATA_IS } });
  } finally { setSyntheticData(false); }
  expect(screenState("/report")).toEqual({ kind: "other", path: "/report" });
});
