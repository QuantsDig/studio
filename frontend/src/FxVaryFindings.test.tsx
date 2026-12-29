import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { FxVaryFindings, dayText } from "./FxVaryFindings";

const t = (columns: string[], rows: unknown[][]) => ({ columns, rows });

it("says why no good place was picked: too few trades, with the least it needs and the most a point had", () => {
  const data = { names: ["fast_n"], metrics: ["trades", "sum_return"], runs: [{ seq: 0, values: [8], numbers: { trades: 2, sum_return: 0.01 } }, { seq: 1, values: [12], numbers: { trades: 4, sum_return: -0.01 } }] };
  render(<FxVaryFindings data={data} names={{}} answer={{ total_runs: 2, narrow: { by: "day_ratio", min_trades: 10, done: [], places: t(["run", "stage", "day_ratio", "near_median"], []), edges: t([], []) } }} />);
  expect(screen.getByRole("status")).toHaveTextContent("良い所を選べませんでした。良い所は取引が10回以上の点から選びますが、そういう点がありませんでした（いちばん多い点で4回）。");
});

it("writes a day of the answer in Japanese", () => {
  expect(dayText("2026-08-04T00:00+09:00")).toBe("2026年8月4日");
  expect(dayText("2026-12-01")).toBe("2026年12月1日");
});

it("says why no place was chosen in numbers, and how often the period kept back was looked at", async () => {
  const { noPlaceText, heldLookText } = await import("./FxVaryFindings");
  const read = { runs: 400, min_trades: 20, with_min_trades: 0, most_trades: 7, counted: 0, positive: 0, median: null, best: null };
  const nw = { by: "sum_pips", min_trades: 20, done: [], places: { columns: [], rows: [] }, edges: { columns: [], rows: [] }, read };
  expect(noPlaceText(nw, 0, false)).toBe("選べる所はありませんでした: 取引が20回以上の通りは 400通りのうち 0通り（いちばん多い通りで7回）。");
  expect(noPlaceText({ ...nw, read: { ...read, with_min_trades: 212, counted: 212, positive: 0, median: -40, best: -3 } }, 0, false))
    .toMatch(/^選べる所はありませんでした: 取引が20回以上の通りは 400通りのうち 212通り、そのうち.*がプラスは 0\/212通り（中央 /);
  expect(noPlaceText(nw, 2, true)).toBeUndefined();
  expect(noPlaceText({ ...nw, read: { ...read, with_min_trades: 212, counted: 212, positive: 0, median: -40, best: -3 } }, 2, false))
    .toMatch(/^選んだ所はどれも.*がプラスではありません（取引が20回以上の 212通りのうち、プラスは 0\/212通り。/);
  expect(noPlaceText({ ...nw, read: undefined }, 0, false)).toBeUndefined();
  expect(heldLookText({ from: "2025-07-01", places: { columns: [], rows: [] }, looks_before: { searched: 3, held: 1 }, unseen: { from: "2026-10-01", days: 60 } }))
    .toBe("確かめた期間（2025年7月1日〜）は、この規則で探す側が以前に 3回見ています。確かめにはなりません。この規則でまだ見ていないのは 2026年10月1日 から（60日）。");
  expect(heldLookText({ from: "2025-07-01", places: { columns: [], rows: [] }, looks_before: { searched: 0, held: 0 }, unseen: null }))
    .toBe("確かめた期間（2025年7月1日〜）は、この規則で探す側では使っていません。この規則でまだ見ていない日は残っていません。");
});
