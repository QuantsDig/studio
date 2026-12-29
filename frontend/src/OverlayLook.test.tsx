import { useState } from "react";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { OverlayTools } from "./FxView";
import { overlayOf, type Overlay } from "./indicators";

afterEach(cleanup);

const KEY = "overlay-look-test";
/** The fold as a screen keeps it: the overlay in state, and its text on the device as the views write it. */
function Holder({ start }: { start?: string }) {
  const [o, setO] = useState<Overlay>(() => overlayOf(start));
  return <OverlayTools overlay={o} setOverlay={n => { setO(n); localStorage.setItem(KEY, JSON.stringify(n)); }} />;
}
const open = () => {
  const fold = screen.getByText(/^重ねる線/).closest("details")!;
  fold.open = true;
  fireEvent(fold, new Event("toggle"));
};
const kept = () => JSON.parse(localStorage.getItem(KEY)!).bb;

it("shows each line of the ボリンジャーバンド on its own with a colour, a kind of line and the band, only once it is on", async () => {
  localStorage.clear();
  render(<Holder />);
  open();
  expect(screen.queryByRole("group", { name: "ボリンジャーバンドの線と帯" })).toBeNull();
  fireEvent.click(await screen.findByLabelText("ボリンジャーバンド"));
  const g = screen.getByRole("group", { name: "ボリンジャーバンドの線と帯" });
  // As met: the centre and ±2σ on, ±1σ and ±3σ off, the band on at ±2σ in blue, 10%.
  expect(screen.getByLabelText("中心線を出す")).toBeChecked();
  expect(screen.getByLabelText("σ（1本目）を出す")).not.toBeChecked();
  expect(screen.getByLabelText("σ（2本目）を出す")).toBeChecked();
  expect(screen.getByLabelText("σ（3本目）を出す")).not.toBeChecked();
  expect(screen.getByLabelText("ボリンジャーバンドのσ（2本目）")).toHaveValue(2);
  expect(screen.getByLabelText("σ（2本目）の色")).toHaveValue("#2563eb");
  expect(screen.getByLabelText("中心線の線の種類")).toHaveValue("dash");
  expect(screen.getByLabelText("帯を塗る")).toBeChecked();
  expect(screen.getByLabelText("帯の範囲")).toHaveValue("s2");
  expect(screen.getByLabelText("帯の色")).toHaveValue("#2563eb");
  expect(screen.getByLabelText("帯の濃さ（%）")).toHaveValue(10);
  expect(g.textContent).toContain("初期値に戻す");
  expect(screen.getByText(/^重ねる線/).textContent).toBe("重ねる線（ボリンジャーバンド 20・±2σ）");
});

it("keeps the changes on the device: lines on and off with no 0, colour, kind of line, any multiple, the band apart from the lines, and gives the first look back", async () => {
  localStorage.clear();
  render(<Holder />);
  open();
  fireEvent.click(await screen.findByLabelText("ボリンジャーバンド"));
  // Only ±1σ and ±3σ shown: the ±2σ lines off, the band of ±2σ stays as it was.
  fireEvent.click(screen.getByLabelText("σ（1本目）を出す"));
  fireEvent.click(screen.getByLabelText("σ（3本目）を出す"));
  fireEvent.click(screen.getByLabelText("σ（2本目）を出す"));
  expect(kept().look.rows).toEqual({ s1: { on: true }, s3: { on: true }, s2: { on: false } });
  expect(kept().look.fill).toBeUndefined();
  expect(screen.getByLabelText("帯を塗る")).toBeChecked();
  expect(screen.getByLabelText("帯の範囲")).toHaveValue("s2");
  // Band only: every line off.
  for (const n of ["中心線", "σ（1本目）", "σ（3本目）"]) fireEvent.click(screen.getByLabelText(`${n}を出す`));
  expect(screen.getByText(/^重ねる線/).textContent).toBe("重ねる線（ボリンジャーバンド 20）");
  // A colour and a kind of line of a row, and any multiple (1.5).
  fireEvent.change(screen.getByLabelText("σ（1本目）の色"), { target: { value: "#aa5500" } });
  fireEvent.change(screen.getByLabelText("σ（1本目）の線の種類"), { target: { value: "dotted" } });
  fireEvent.change(screen.getByLabelText("ボリンジャーバンドのσ（1本目）"), { target: { value: "1.5" } });
  expect(kept().p).toEqual([20, 1.5, 2, 3]);
  expect(kept().look.rows.s1).toEqual({ on: false, colour: "#aa5500", dash: "dotted" });
  // The band: its range, colour and opacity; off and on again.
  fireEvent.change(screen.getByLabelText("帯の範囲"), { target: { value: "s1" } });
  fireEvent.change(screen.getByLabelText("帯の色"), { target: { value: "#00aa00" } });
  fireEvent.change(screen.getByLabelText("帯の濃さ（%）"), { target: { value: "40" } });
  expect(kept().look.fill).toEqual({ range: "s1", colour: "#00aa00", opacity: 40 });
  fireEvent.click(screen.getByLabelText("帯を塗る"));
  expect(kept().look.fill.on).toBe(false);
  // A fresh screen reads the same back (the settings stay across a reload).
  cleanup();
  render(<Holder start={localStorage.getItem(KEY)!} />);
  open();
  expect(screen.getByLabelText("σ（1本目）の色")).toHaveValue("#aa5500");
  expect(screen.getByLabelText("ボリンジャーバンドのσ（1本目）")).toHaveValue(1.5);
  expect(screen.getByLabelText("帯を塗る")).not.toBeChecked();
  expect(screen.getByLabelText("帯の範囲")).toHaveValue("s1");
  // 初期値に戻す: the numbers and the look of this indicator come back, it stays on.
  fireEvent.click(screen.getByRole("button", { name: "初期値に戻す" }));
  expect(kept()).toEqual({ on: true, v: 2, p: [20, 1, 2, 3] });
  expect(screen.getByLabelText("帯を塗る")).toBeChecked();
  expect(screen.getByLabelText("σ（2本目）を出す")).toBeChecked();
});

it("reads a ボリンジャーバンド kept before the look as the lines and band it was", async () => {
  localStorage.clear();
  render(<Holder start={JSON.stringify({ bb: { on: true, p: [30, 2, 3, 1] } })} />);
  open();
  expect(screen.getByText(/^重ねる線/).textContent).toBe("重ねる線（ボリンジャーバンド 30・±1σ・±2σ・±3σ）");
  expect(screen.getByLabelText("σ（1本目）を出す")).toBeChecked();
  expect(screen.getByLabelText("σ（3本目）を出す")).toBeChecked();
  expect(screen.getByLabelText("帯の範囲")).toHaveValue("s2");
});

it("says the multiples of the lines shown smallest first, whichever row holds them", async () => {
  localStorage.clear();
  // Kept before the look: 2, 2.5 and 3.5 (2 stays at its row of 2σ, the others take the rows left: 2.5 at the first, 3.5 at the third).
  render(<Holder start={JSON.stringify({ bb: { on: true, p: [20, 2, 2.5, 3.5] } })} />);
  expect(screen.getByText(/^重ねる線/).textContent).toBe("重ねる線（ボリンジャーバンド 20・±2σ・±2.5σ・±3.5σ）");
});

it("sets the colour and kind of line of a moving average, and of each line and the cloud of 一目均衡表, and gives them back", async () => {
  localStorage.clear();
  render(<Holder />);
  open();
  fireEvent.click(await screen.findByLabelText("EMA"));
  const g = screen.getByRole("group", { name: "EMAの線と帯" });
  // The one line has no box to switch it off, only its colour and kind of line.
  expect(g.querySelector('input[type="checkbox"]')).toBeNull();
  expect(screen.getByLabelText("線の色")).toHaveValue("#0f766e");
  fireEvent.change(screen.getByLabelText("線の色"), { target: { value: "#123456" } });
  fireEvent.change(screen.getByLabelText("線の線の種類"), { target: { value: "dash" } });
  expect(JSON.parse(localStorage.getItem(KEY)!).ema).toEqual({ on: true, p: [50], look: { rows: { line: { colour: "#123456", dash: "dash" } } } });
  fireEvent.click(screen.getByRole("button", { name: "初期値に戻す" }));
  expect(JSON.parse(localStorage.getItem(KEY)!).ema).toEqual({ on: true, p: [50] });
  // 一目均衡表: five lines and the cloud (no range to choose).
  fireEvent.click(screen.getByLabelText("一目均衡表"));
  const gi = within(screen.getByRole("group", { name: "一目均衡表の線と帯" }));
  expect(gi.getByLabelText("遅行の線の種類")).toHaveValue("dash");
  fireEvent.click(gi.getByLabelText("転換線を出す"));
  fireEvent.click(gi.getByLabelText("雲を塗る"));
  fireEvent.change(gi.getByLabelText("雲の濃さ（%）"), { target: { value: "30" } });
  expect(gi.queryByLabelText("雲の範囲")).toBeNull();
  expect(JSON.parse(localStorage.getItem(KEY)!).ichimoku.look).toEqual({ rows: { tenkan: { on: false } }, fill: { on: false, opacity: 30 } });
});
