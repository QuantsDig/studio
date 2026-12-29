// The "read this first" part of an おまかせ search's result (旧番号 2033): its words read in both languages, and no key shows through as text.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { FxVaryFindings, dayText, heldLookText, noPlaceText, type SearchAnswer } from "./FxVaryFindings";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); });

const tb = (columns: string[], rows: unknown[][]) => ({ columns, rows });
const run = (seq: number, values: number[], trades: number, sum: number) => ({ seq, values, numbers: { trades, sum_return: sum, wins: 5, losses: 3, sum_pips: sum * 100 } });
const data = { names: ["fast_n", "slow_n"], metrics: ["trades", "sum_return", "sum_pips"], runs: [run(1, [10, 40], 8, 0.05), run(2, [14, 50], 6, -0.01)] };
const names = { fast_n: { label: "Fast period", whole: true, from: 2, to: 30 }, slow_n: { label: "Slow period", whole: true, from: 20, to: 80 } };
const read = { runs: 300, min_trades: 10, with_min_trades: 212, most_trades: 31, counted: 212, positive: 90, median: 12.3, best: 80 };
const answer: SearchAnswer = {
  total_runs: 1234,
  tried_before: { queries: 2, runs: 500, added_at_most: 40, lines_unreadable: 0 },
  effects: { by: "sum_pips", parts: 4, runs: 300, left_out: 5, min_trades: 10, all: { positive_share: 0.4, median: 12.3, ranges: tb([], []) },
    names: tb(["name", "width", "agree", "parts_read", "best_bin", "worst_bin"], [["fast_n", 10, 3, 4, 1, 0], ["slow_n", 4, 2, 4, 0, 1]]),
    bins: tb(["name", "bin", "from", "to"], [["fast_n", 0, 2, 10], ["fast_n", 1, 10, 20], ["slow_n", 0, 20, 50], ["slow_n", 1, 50, 80]]),
    pairs: tb(["a", "b", "x", "width"], [["fast_n", "slow_n", null, 8]]) },
  narrow: { by: "sum_pips", min_trades: 10, done: [{ stage: 1, runs: 30, half_width: 0.1 }], read,
    places: tb(["run", "stage", "sum_pips", "near_median"], [[1, 1, 12, 5], [2, 1, -3, -4]]), edges: tb(["x", "name", "side"], [[0, "fast_n", "from"]]),
    alike: tb(["run", "runs", "fast_n", "slow_n"], [[1, 6, [8, 12], [30, 45]]]) },
  hold: { from: "2026-04-01", search_to: "2026-04-01",
    places: tb(["run", "period", "sum_return", "wins", "losses", "trades", "sum_pips"], [[1, "search", 0.05, 5, 3, 8, 20], [1, "hold", -0.01, 1, 2, 3, -5], [2, "search", -0.01, 2, 4, 6, -3], [2, "hold", 0.02, 0, 0, 0, 7]]),
    sample: { by: "sum_pips", runs: 300, left_out: 0, columns: [], rows: [["search", 300, 0.4], ["hold", 280, 0.3]], rank_corr: 0.12 },
    looks_before: { searched: 1, held: 0 }, unseen: { from: "2026-10-01", days: 60 } },
};

it("keeps the Japanese words of the screen as they were", () => {
  render(<FxVaryFindings answer={answer} data={data} names={names} />);
  expect(screen.getByRole("region", { name: "まず読む" })).toBeTruthy();
  const text = document.body.textContent ?? "";
  expect(text).toContain("今回 1,234通り試しました（この規則では以前にも 540通りまで）。");
  expect(text).toContain("確かめた期間（2026年4月1日〜）は、この規則で探す側が以前に 1回見ています。確かめにはなりません。この規則でまだ見ていないのは 2026年10月1日 から（60日）。");
  expect(text).toContain("探した期間は 2026年4月1日 の前まで。取引10回以上の 300点を数えています（ほか 5点は数えていません）。");
  expect(text).toContain("（5勝3敗）");
  expect(text).toContain("（取引なし）");
  expect(text).toContain("所 1　Fast period 10（8〜12）・Slow period 40（30〜45）");
  expect(text).toContain("同じくらい良かった通り 6・その点");
  expect(text).toContain("Fast period（下の端）");
});

it("reads the whole result in English, with no Japanese outside the glossary's own names and no key showing through", () => {
  setLang("en");
  let applied: Record<string, number> | undefined;
  const { container } = render(<FxVaryFindings answer={answer} data={data} names={names} onApply={v => { applied = v; }} next={{ pairs: () => {}, longer: () => {} }} />);
  const text = container.textContent ?? "";
  expect(screen.getByRole("region", { name: "Read first" })).toBeTruthy();
  expect(text).toContain("1,234 runs tried this time (this rule had up to 540 runs tried before).");
  expect(text).toContain("The values of the good places are also run on the period not used for the search (4/1/2026 onward) and shown side by side.");
  expect(text).toContain("The validation period (4/1/2026 onward) has been looked at by the search side of this rule 1 time before, so it is not a real check. Not yet looked at by this rule: from 10/1/2026 (60 days).");
  expect(text).toContain("The search period ends before 4/1/2026. 300 points with 10 or more trades are counted (5 more points are not counted).");
  expect(text).toContain("Place 1");
  expect(text).toContain("(5W 3L)");
  expect(text).toContain("(no trades)");
  expect(text).toContain("Place 1 Fast period 10 (8 to 12), Slow period 40 (30 to 45)");
  expect(text).toContain("Runs about as good: 6; Point");
  expect(text).toContain("Fast period (lower end)");
  expect(text).toContain("2 searches, 500 runs + up to 40 refined");
  expect(text).toContain("Rank correlation of");
  expect(text).toContain("between the search period and the validation period, over all points: +0.12.");
  expect(text).toContain("Fast period × Slow period");
  expect(text).toContain("2 to 10");
  fireEvent.click(screen.getAllByRole("button", { name: "Put these values back into the rule" })[0]);
  expect(screen.getByRole("group", { name: "Put place 1 back into the rule" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Rewrite" }));
  expect(applied).toEqual({ fast_n: 10, slow_n: 40 });
  // The 「?」 chips keep the glossary's own (Japanese) names; everything else is English.
  const clone = container.cloneNode(true) as HTMLElement;
  clone.querySelectorAll(".term").forEach(e => e.remove());
  expect(clone.textContent).not.toMatch(written);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
  for (const el of Array.from(container.querySelectorAll("[aria-label],[data-label]")).filter(e => !e.closest(".term"))) {
    expect(`${el.getAttribute("aria-label") ?? ""}${el.getAttribute("data-label") ?? ""}`).not.toMatch(written);
  }
});

it("writes the days and the reasons no place was chosen in English", () => {
  setLang("en");
  expect(dayText("2026-08-04T00:00+09:00")).toBe("8/4/2026");
  const nw = { by: "sum_pips", min_trades: 20, done: [], places: tb([], []), edges: tb([], []), read: { runs: 400, min_trades: 20, with_min_trades: 0, most_trades: 7, counted: 0, positive: 0, median: null, best: null } };
  expect(noPlaceText(nw, 0, false)).toBe("No place could be chosen: of 400 runs, none has 20 or more trades (the most any run made is 7).");
  expect(noPlaceText({ ...nw, read: { ...nw.read, with_min_trades: 212, counted: 212, median: -40, best: -3 } }, 0, false))
    .toMatch(/^No place could be chosen: of 400 runs, 212 have 20 or more trades, and of those 0\/212 have a positive “.+” \(median .+, largest .+\)\.$/);
  expect(heldLookText({ from: "2025-07-01", places: tb([], []), looks_before: { searched: 3, held: 1 }, unseen: null }))
    .toBe("The validation period (7/1/2025 onward) has been looked at by the search side of this rule 3 times before, so it is not a real check. No days remain that this rule has not looked at.");
  expect(heldLookText({ from: "2025-07-01", places: tb([], []), looks_before: { searched: 0, held: 0 } }))
    .toBe("The validation period (7/1/2025 onward) has not been used by the search side of this rule.");
});

it("says there are no places and what to try next, in English", () => {
  setLang("en");
  const empty: SearchAnswer = { total_runs: 2, narrow: { by: "day_ratio", min_trades: 10, done: [], places: tb(["run", "stage", "day_ratio", "near_median"], []), edges: tb([], []) } };
  const { container, rerender } = render(<FxVaryFindings data={data} names={{}} answer={empty} />);
  expect(screen.getByRole("status").textContent).toContain("No good place could be chosen. Good places are chosen from points with 10 or more trades, but there were none (the most any point made is 8).");
  const read = { runs: 300, min_trades: 10, with_min_trades: 0, most_trades: 4, counted: 0, positive: 0, median: null, best: null };
  rerender(<FxVaryFindings data={data} names={{}} answer={{ ...empty, narrow: { ...empty.narrow!, read } }} next={{ pairs: () => {}, longer: () => {} }} />);
  expect(screen.getByRole("status").textContent).toContain("No place could be chosen: of 300 runs, none has 10 or more trades (the most any run made is 4).");
  expect(screen.getByRole("button", { name: "Try the other pairs together" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Make the period longer" })).toBeTruthy();
  const clone = container.cloneNode(true) as HTMLElement;
  clone.querySelectorAll(".term").forEach(e => e.remove());
  expect(clone.textContent).not.toMatch(written);
});
