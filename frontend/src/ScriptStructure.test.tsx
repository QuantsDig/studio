import { fireEvent, render, screen, within } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useState } from "react";
import { FxScriptStructure, ScriptStructure } from "./ScriptStructure";
import { DslEditor } from "./DslEditor";
import { moveCaret, selectionOf } from "./scriptEditorTest";
import type { ScriptArgument, JpScriptVariable } from "./api";

const span = (start: number, end: number) => ({ start, end });
const variables: JpScriptVariable[] = [
  { name: "liquidity", span: span(10, 40), body: span(22, 40), kind: "market", used: true, comment: null },
  { name: "stop", span: span(41, 80), body: span(48, 80), kind: "position", used: true, comment: null },
  { name: "spare", span: span(81, 100), body: span(89, 100), kind: "market", used: false, comment: null },
];
const args: ScriptArgument[] = [
  { call: "entry", index: 1, name: null, span: span(150, 172), expanded: "(s.close) > (s.open) * 1.01" },
  { call: "entry", index: 0, name: "liquidity", span: span(130, 139), expanded: "(s.close > 100)" },
  { call: "exit", index: 0, name: "stop", span: span(200, 204), expanded: "(position.bars_held >= 6)" },
];

it("puts a variable's @comment first in the conditions, on the same line as its name, and the name alone for one without", () => {
  const withComment = variables.map(v => v.name === "liquidity" ? { ...v, comment: "出来高が薄い銘柄を外す" } : v);
  render(<ScriptStructure variables={withComment} args={args} onJump={() => {}} />);
  const entry = screen.getByRole("region", { name: "買う（entry）" });
  // The comment is the main text (the button); the name follows it, small, in the same item.
  const main = within(entry).getByRole("button", { name: "出来高が薄い銘柄を外す" });
  expect(main.closest("li")).toHaveTextContent("出来高が薄い銘柄を外す liquidity");
  expect(within(entry).queryByRole("button", { name: "liquidity" })).toBeNull();
  // A variable without a comment stays by its name.
  expect(within(screen.getByRole("region", { name: "売る（exit）" })).getByRole("button", { name: "stop" })).toBeInTheDocument();
});

it("lists the variables by what they read and each statement's conditions, and moves the editor to the one pressed", () => {
  const jump = vi.fn();
  render(<ScriptStructure variables={variables} args={args} onJump={jump} />);
  const panel = screen.getByRole("complementary", { name: "構成" });
  expect(panel).toHaveTextContent("変数 3個（市場の値 2・保有を読む 1）");
  // An unused variable is named, and pressing it moves to its statement.
  fireEvent.click(within(panel).getByRole("button", { name: "spare" }));
  expect(jump).toHaveBeenLastCalledWith(span(81, 100));
  const entry = within(panel).getByRole("region", { name: "買う（entry）" });
  expect(entry).toHaveTextContent("条件2つ・すべて真のとき");
  // The conditions come in their order; a bare variable by its name, another expression as written (expanded), whole in the tooltip.
  expect(within(entry).getAllByRole("button").map(b => b.textContent)).toEqual(["liquidity", "(s.close) > (s.open) * 1.01"]);
  expect(within(entry).getByRole("button", { name: "(s.close) > (s.open) * 1.01" })).toHaveAttribute("title", "(s.close) > (s.open) * 1.01");
  fireEvent.click(within(entry).getByRole("button", { name: "liquidity" }));
  expect(jump).toHaveBeenLastCalledWith(span(130, 139));
  // What a name stands for opens in place; an expression shown whole has nothing more to open.
  expect(within(entry).getAllByText("式を全部見る")).toHaveLength(1);
  expect(within(entry).getByText("(s.close > 100)")).toBeInTheDocument();
  const exit = within(panel).getByRole("region", { name: "売る（exit）" });
  expect(exit).toHaveTextContent("どれかが真のとき");
  expect(exit).toHaveTextContent("保有を読む");
  // A statement the script does not have is not shown.
  expect(within(panel).queryByRole("region", { name: "選別（select）" })).toBeNull();
});

it("moves the editor's selection to a span, again for the same span after the caret moved", () => {
  function Host() {
    const [reveal, setReveal] = useState<{ start: number; end: number; nonce: number }>();
    return <>
      <button type="button" onClick={() => setReveal(r => ({ start: 4, end: 9, nonce: (r?.nonce ?? 0) + 1 }))}>go</button>
      <DslEditor label="スクリプト" value={"abc\nlonger"} onChange={() => {}} help={undefined} diagnostics={[]} reveal={reveal} />
    </>;
  }
  render(<Host />);
  const area = screen.getByRole("textbox", { name: "スクリプト" });
  fireEvent.click(screen.getByRole("button", { name: "go" }));
  expect(selectionOf(area)).toEqual([4, 9]);
  moveCaret(area, 0);
  fireEvent.click(screen.getByRole("button", { name: "go" }));
  expect(selectionOf(area)).toEqual([4, 9]);
});

it("opens the whole of an expression the list cuts, on a tap (a title shows nothing on a phone)", () => {
  const long = "rank(s.adj_close / rolling_max(s.adj_close, 250)) > 0.2 & rank(rolling_std(pct_change(s.adj_close, 1), 60)) > 0.2";
  render(<ScriptStructure variables={[]} args={[{ call: "entry", index: 0, name: null, span: span(0, 10), expanded: long }]} onJump={() => {}} />);
  const row = screen.getByRole("region", { name: "買う（entry）" });
  expect(within(row).getByRole("button").textContent!.endsWith("…")).toBe(true);
  expect(within(row).getByText(long)).toBeInTheDocument();
  expect(within(row).getByText("式を全部見る")).toBeInTheDocument();
});

/** ユーザー要望 2026-11-21: to read the names and comments, one need not open the editor (no button moves anything; nothing there can be edited). */
it("reads as plain text without an editor, with the parameters and their comments above the conditions", () => {
  const withComment = variables.map(v => v.name === "liquidity" ? { ...v, comment: "出来高が薄い銘柄を外す" } : v);
  render(<ScriptStructure variables={withComment} args={args} title="構成（読むだけ）"
    parameters={[{ name: "n", kind: "Int", default: 20, comment: "何日の平均で見るか" }, { name: "k", kind: "Number", default: 1.5 }]} />);
  const panel = screen.getByRole("complementary", { name: "構成（読むだけ）" });
  expect(within(panel).queryAllByRole("button")).toHaveLength(0);
  expect(within(screen.getByRole("region", { name: "買う（entry）" })).getByText("出来高が薄い銘柄を外す").closest("li")).toHaveTextContent("出来高が薄い銘柄を外す liquidity");
  const parameters = within(panel).getByRole("region", { name: "parameter" });
  expect(parameters).toHaveTextContent("何日の平均で見るか $n（整数） 既定 20");
  expect(parameters).toHaveTextContent("$k（数） 説明なし（@comment で書けます） 既定 1.5");
});

it("reads an FX script's structure from its rules: the variables the rules read, and each side", () => {
  const jumps: unknown[] = [];
  const script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\n\nfast = ema(m.close, 12, start=first)\nslow = ema(m.close, 26, start=first)\nidle = m.close\n";
  render(<FxScriptStructure script={script} onJump={s => jumps.push(s)}
    variables={[{ name: "fast", comment: null }, { name: "slow", comment: "長いEMA" }, { name: "idle", comment: null }]}
    fx={{ let: { fast: "ema(m.close, 12, start=first)", slow: "ema(m.close, 26, start=first)", idle: "m.close" },
      long: { entry: "fast > slow & m.hour == 9", exit: "fast < slow", stop_loss: 0.002, take_profit: 0.004, max_bars: 48 },
      short: { entry: "fast < slow & m.hour == 9", exit: null, stop_loss: 0.002, take_profit: null, max_bars: null } }} />);
  const head = screen.getByText(/^変数 3個/);
  expect(head.textContent).toContain("使っていない: idle");
  expect(head.textContent).not.toContain("fast");
  const long = screen.getByRole("region", { name: "買いから入る" });
  expect(long.textContent).toContain("建てる条件（entry）: fast > slow & m.hour == 9");
  expect(long.textContent).toContain("損切り（stop_loss）: 建値の0.2%");
  expect(long.textContent).toContain("最長の足数（max_bars）: 48本");
  const short = screen.getByRole("region", { name: "売りから入る" });
  expect(short.textContent).not.toContain("決済の条件");
  fireEvent.click(screen.getAllByRole("button", { name: "fast" })[0]);
  expect(jumps[0]).toEqual({ start: 50, end: 54 });
});

it("lists the stop moved while held and the levels by the close when written, and says such a Strategy is for trials only (旧番号 1503)", () => {
  render(<FxScriptStructure variables={[{ name: "atr", comment: null }]}
    fx={{ let: { atr: "rolling_mean(m.high - m.low, 14)" },
      long: { entry: "m.close > m.open", exit: null, stop_loss: 0.003, take_profit: null, max_bars: null,
        stop_trail: "atr / m.close * 2", stop_breakeven: 0.001, stop_step: 0.0005, take_profit_close: 0.004 },
      short: null }} />);
  const long = screen.getByRole("region", { name: "買いから入る" });
  expect(long.textContent).toContain("損切りを終値に寄せる（stop_trail）: atr / m.close * 2");
  expect(long.textContent).toContain("損切りを建値へ動かす（stop_breakeven）: 建値の0.1%有利になったら");
  expect(long.textContent).toContain("動かす最小の幅（stop_step）: 建値の0.05%");
  expect(long.textContent).toContain("終値で見る利確（take_profit_close）: 建値の0.4%");
  expect(long.textContent).not.toContain("stop_loss_close");
  expect(screen.getByRole("note")).toHaveTextContent("試算はできますが、為替の画面の合図と自動売買にはまだ結び付けられません");
  // The variable read only by stop_trail is used.
  expect(screen.getByText(/^変数 1個/).textContent).not.toContain("使っていない");
});

it("says nothing of trials only for a script without those statements", () => {
  render(<FxScriptStructure variables={[]} fx={{ let: {}, long: { entry: "m.close > m.open", stop_loss: 0.002 }, short: null }} />);
  expect(screen.queryByRole("note")).toBeNull();
});

it("moves the editor to a carry row's name and says a Strategy with one is for trials only (旧番号 1524)", () => {
  const jumps: unknown[] = [];
  const script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\ncarry a = if(m.close > m.open, prev.a + 1, 0) from 0\nentry(a > 3)\nstop_loss(0.002)\n";
  render(<FxScriptStructure script={script} onJump={s => jumps.push(s)} variables={[{ name: "a", comment: null }]}
    fx={{ let: { a: "carry if(m.close > m.open, prev.a + 1, 0) from 0" }, long: { entry: "a > 3", stop_loss: 0.002 }, short: null }} />);
  expect(screen.getByRole("note")).toHaveTextContent("足ごとに持ち越す値（carry）");
  fireEvent.click(screen.getByRole("button", { name: "a" }));
  // The name itself, not the "a" of the word carry.
  expect(jumps[0]).toEqual({ start: 55, end: 56 });
});

it("lists the later stages (exit2〜exit4) each under its own heading, as the first", () => {
  const staged: ScriptArgument[] = [
    { call: "exit1", index: 0, name: null, span: span(10, 20), expanded: "(s.close > position.entry_price * 1.1)" },
    { call: "exit2", index: 0, name: null, span: span(30, 40), expanded: "(s.close > position.entry_price * 1.2)" },
    { call: "exit3", index: 0, name: null, span: span(50, 60), expanded: "(s.close > position.entry_price * 1.3)" },
    { call: "exit4", index: 0, name: "stop", span: span(70, 74), expanded: "(position.bars_held >= 6)" },
  ];
  const jump = vi.fn();
  render(<ScriptStructure variables={variables} args={staged} onJump={jump} />);
  for (const title of ["第1段の売り（exit1）", "第2段の売り（exit2）", "第3段の売り（exit3）", "第4段の売り（exit4）"]) {
    expect(screen.getByRole("region", { name: title })).toHaveTextContent("条件1つ・どれかが真のとき");
  }
  fireEvent.click(within(screen.getByRole("region", { name: "第4段の売り（exit4）" })).getByRole("button", { name: "stop" }));
  expect(jump).toHaveBeenLastCalledWith(span(70, 74));
});
