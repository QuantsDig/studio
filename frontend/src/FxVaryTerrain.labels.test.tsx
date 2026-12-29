import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { FxVaryTerrain, labelsOf } from "./FxVaryTerrain";
import { varyRuns } from "./fxVaryLogic";

const runs = varyRuns({ columns: ["take_profit", "stop_loss", "max_bars", "trades", "sum_pips"], rows: [
  [0.004, 0.002, 48, 30, 10], [0.008, 0.002, 48, 30, 20], [0.004, 0.001, 48, 30, -5], [0.008, 0.001, 48, 30, 15],
  [0.004, 0.002, 96, 30, 11], [0.008, 0.002, 96, 30, 21], [0.004, 0.001, 96, 30, -4], [0.008, 0.001, 96, 30, 16],
] });

/**
 * D: under 「効く2つの地形: 利確の幅（値に対する比） × 損切りの幅（値に対する比）」 the axes said take_profit and stop_loss. The words
 * of 値を振る are shown, with the name of the query after them in the fields; a QQL result (no words) keeps the names as written.
 */
it("shows the axes and the held names in the words of 値を振る, with the name in the query beside them", () => {
  const labels = labelsOf({ take_profit: { label: "利確の幅（値に対する比）" }, stop_loss: { label: "損切りの幅（値に対する比）" }, max_bars: { label: "持つ足の数の上限" }, other: {} });
  expect(labels).toEqual({ take_profit: "利確の幅（値に対する比）", stop_loss: "損切りの幅（値に対する比）", max_bars: "持つ足の数の上限" });
  render(<FxVaryTerrain data={runs} total={8} labels={labels} />);
  expect(screen.getAllByRole("option", { name: "利確の幅（値に対する比）（take_profit）" }).length).toBeGreaterThan(0);
  expect(screen.getAllByRole("option", { name: "損切りの幅（値に対する比）（stop_loss）" }).length).toBeGreaterThan(0);
  expect(screen.getByText(/持つ足の数の上限（max_bars） を/)).toBeInTheDocument();
  expect(screen.getByRole("img", { name: /利確の幅（値に対する比）と損切りの幅（値に対する比）ごとの/ })).toBeInTheDocument();
  expect(screen.queryByRole("option", { name: "take_profit" })).toBeNull();
});

it("keeps the names as written where no words are given (a QQL result)", () => {
  render(<FxVaryTerrain data={runs} total={8} />);
  expect(screen.getAllByRole("option", { name: "take_profit" }).length).toBeGreaterThan(0);
  expect(screen.getByRole("img", { name: /take_profitとstop_lossごとの/ })).toBeInTheDocument();
});
