import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { FxVaryTerrain, TURNING_GLOWS, spinWait } from "./FxVaryTerrain";
import { varyRuns } from "./fxVaryLogic";

const runs = varyRuns({ columns: ["take_profit", "stop_loss", "trades", "sum_pips"], rows: [
  [0.004, 0.002, 30, 10], [0.008, 0.002, 30, 20], [0.004, 0.001, 30, -5], [0.008, 0.001, 30, 15],
] });

// The frames are run by hand (the turn follows the clock handed to each frame; `gap` is the time between frames).
let ids = new Map<number, FrameRequestCallback>();
let clock = 1000;
let next = 0;
const frames = (n: number, gap = 16) => { for (let i = 0; i < n; i++) { const now = (clock += gap); const todo = [...ids.values()]; ids = new Map(); act(() => { todo.forEach(f => f(now)); }); } };

beforeEach(() => {
  ids = new Map(); clock = 1000;
  vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { ids.set(++next, f); return next; });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => { ids.delete(id); });
  vi.spyOn(performance, "now").mockImplementation(() => clock);
});
afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

// The view is off its first place once it has turned (the button to bring it back shows then).
const reset = () => screen.queryByRole("button", { name: "視点を戻す" });
const canvas = () => screen.getByRole("img", { name: /take_profitとstop_loss/ });

it("turns from the start, and the button says how to stop", () => {
  render(<FxVaryTerrain data={runs} total={4} />);
  expect(screen.getByRole("button", { name: "回すのを止める" })).toHaveAttribute("aria-pressed", "true");
  expect(reset()).toBeNull();
  frames(5);
  expect(reset()).not.toBeNull();
});

it("stops where it is when the figure is touched, and turns again when asked", () => {
  render(<FxVaryTerrain data={runs} total={4} />);
  frames(3);
  fireEvent.pointerDown(canvas(), { clientX: 10, clientY: 10, pointerId: 1 });
  expect(screen.getByRole("button", { name: "ゆっくり回す" })).toHaveAttribute("aria-pressed", "false");
  fireEvent.click(reset()!); // back to the first view, still stopped
  frames(5);
  expect(reset()).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "ゆっくり回す" }));
  frames(3);
  expect(reset()).not.toBeNull();
});

it("stays stopped after 真上から and back to 3D when it was stopped by the button", () => {
  render(<FxVaryTerrain data={runs} total={4} />);
  fireEvent.click(screen.getByRole("button", { name: "回すのを止める" }));
  fireEvent.click(screen.getByRole("button", { name: "真上から" }));
  expect(screen.queryByRole("button", { name: /回す/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "3D" }));
  expect(screen.getByRole("button", { name: "ゆっくり回す" })).toHaveAttribute("aria-pressed", "false");
});

it("holds while a mouse is over the figure, and goes on when it leaves", () => {
  render(<FxVaryTerrain data={runs} total={4} />);
  fireEvent.pointerEnter(canvas(), { pointerType: "mouse" });
  frames(5);
  expect(reset()).toBeNull();
  fireEvent.pointerLeave(canvas());
  frames(3);
  expect(reset()).not.toBeNull();
});

it("waits at least a frame of 30 a second, and three times the drawing when that is longer", () => {
  expect(spinWait(2)).toBe(33);
  expect(spinWait(11)).toBe(33);
  expect(spinWait(90)).toBe(270);
});

it("still turns when the frames are slow (the angle follows the clock)", () => {
  render(<FxVaryTerrain data={runs} total={4} />);
  frames(6, 100);
  expect(reset()).not.toBeNull();
});

it("does not turn by itself where the system asks for less motion, and offers no button", () => {
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: q.includes("prefers-reduced-motion"), media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }));
  render(<FxVaryTerrain data={runs} total={4} />);
  frames(5);
  expect(reset()).toBeNull();
  expect(screen.queryByRole("button", { name: /回す/ })).toBeNull();
  expect(screen.getByText(/3D はドラッグで回し/).textContent).not.toContain("自動で回り");
});

// A canvas that counts what is drawn (jsdom has none).
const recorder = () => {
  const calls: Record<string, number> = {};
  const g: object = new Proxy({}, { get: (_t, k: string) => () => { calls[k] = (calls[k] ?? 0) + 1; return g; }, set: () => true });
  return { calls, g };
};

it("draws a coarser surface and no glows round many points while it turns, and everything once it stops", () => {
  const { calls, g } = recorder();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => g) as never);
  const rows: number[][] = [];
  for (let i = 0; i < 40; i++) for (let j = 0; j < 40; j++) rows.push([0.002 + i * 0.0001, 0.001 + j * 0.0001, 30, Math.round(100 * Math.sin(i / 5) * Math.cos(j / 5))]);
  const many = varyRuns({ columns: ["take_profit", "stop_loss", "trades", "sum_pips"], rows });
  expect(rows.length).toBeGreaterThan(TURNING_GLOWS);
  render(<FxVaryTerrain data={many} total={rows.length} />);
  frames(40, 100); // the runs have all landed
  for (const k of Object.keys(calls)) delete calls[k];
  frames(3, 40);
  const turningFills = calls.fill / calls.setTransform, turningGlows = calls.drawImage ?? 0;
  expect(turningGlows).toBe(0);
  fireEvent.pointerDown(screen.getByRole("img", { name: /take_profitとstop_loss/ }), { clientX: 10, clientY: 10, pointerId: 1 });
  frames(2);
  for (const k of Object.keys(calls)) delete calls[k];
  fireEvent.click(screen.getByRole("button", { name: "視点を戻す" }));
  expect(calls.drawImage).toBeGreaterThanOrEqual(rows.length);
  // The mesh has fewer cells while it turns (fills for each drawing).
  expect(turningFills).toBeLessThan(calls.fill / calls.setTransform);
});

// A matchMedia the test can change (the system's setting turned on or off while the page is open).
const motionSetting = () => {
  const listeners = new Set<() => void>();
  const state = { reduce: false };
  vi.stubGlobal("matchMedia", (q: string) => ({
    get matches() { return q.includes("prefers-reduced-motion") && state.reduce; }, media: q,
    addEventListener: (_: string, f: () => void) => listeners.add(f), removeEventListener: (_: string, f: () => void) => listeners.delete(f),
    addListener: (f: () => void) => listeners.add(f), removeListener: (f: () => void) => listeners.delete(f),
  }));
  return { set: (reduce: boolean) => { state.reduce = reduce; act(() => { listeners.forEach(f => f()); }); } };
};
const drawsOver = (calls: Record<string, number>, n: number) => { for (const k of Object.keys(calls)) delete calls[k]; frames(n, 40); return calls.setTransform ?? 0; };

it("stops turning at once when the system is set to less motion while it turns (the button goes with it), and turns again when that is set back", () => {
  const { calls, g } = recorder();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => g) as never);
  const setting = motionSetting();
  render(<FxVaryTerrain data={runs} total={4} />);
  frames(30, 100); // landed
  expect(drawsOver(calls, 5)).toBeGreaterThan(0); // it turns
  setting.set(true);
  expect(screen.queryByRole("button", { name: /回す/ })).toBeNull();
  expect(drawsOver(calls, 5)).toBe(0); // and nothing turns without the button to stop it
  setting.set(false);
  expect(screen.getByRole("button", { name: "回すのを止める" })).toHaveAttribute("aria-pressed", "true");
  expect(drawsOver(calls, 5)).toBeGreaterThan(0);
});

it("does not turn again after the setting is back when it was stopped before", () => {
  const { calls, g } = recorder();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => g) as never);
  const setting = motionSetting();
  render(<FxVaryTerrain data={runs} total={4} />);
  frames(30, 100);
  fireEvent.click(screen.getByRole("button", { name: "回すのを止める" }));
  setting.set(true);
  setting.set(false);
  expect(screen.getByRole("button", { name: "ゆっくり回す" })).toHaveAttribute("aria-pressed", "false");
  expect(drawsOver(calls, 5)).toBe(0);
});

it("zooms only with Ctrl and the wheel (or a pinch), and lets a plain wheel scroll the page", () => {
  render(<FxVaryTerrain data={runs} total={4} />);
  fireEvent.click(screen.getByRole("button", { name: "回すのを止める" }));
  expect(reset()).toBeNull();
  // A plain wheel is not taken: the page scrolls, the view stays.
  expect(fireEvent.wheel(canvas(), { deltaY: -100 })).toBe(true);
  expect(reset()).toBeNull();
  // Ctrl + the wheel brings it nearer, and the page's own zoom is kept off.
  expect(fireEvent.wheel(canvas(), { deltaY: -100, ctrlKey: true })).toBe(false);
  expect(reset()).not.toBeNull();
});
