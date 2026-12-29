// The Entry/Exit grade tables and the two sides of E (旧番号 2033): their words read in both languages, and no key shows through as text.
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import type { GradeDistribution, InstrumentGrade } from "./api";
import { ESides } from "./ESides";
import { GradePanel } from "./GradePanel";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); });

const dist = (over: Partial<GradeDistribution> = {}): GradeDistribution => ({ count: 1200, mean: 0.021, median: 0.014, p05: -0.08, p95: 0.12, positive: 0.55, ...over });
const grade: InstrumentGrade = {
  entry: {
    qualified_days: 100000, lit_days: 2500, lit_share: 0.025, lit_instruments: 400, gap: dist({ mean: 0.004, median: 0.002 }),
    horizons: [1, 5].map(h => ({ h, return: dist(), excess: dist({ mean: 0.004, median: 0.003 }), same_day_mean: 0.006, max_drawdown: dist({ median: -0.03 }), max_runup: dist({ median: 0.05 }) })),
  },
  exit: {
    trades: { total: 300, closed: 280, open: 20, first_stage: 40 },
    all_trades: { return: dist({ count: 300 }), days: dist({ median: 12, mean: 14.2, p05: 3, p95: 38 }), max_drawdown: dist({ median: -0.06 }), max_runup: dist({ median: 0.11 }) },
    closed: { return: dist({ count: 280 }), sale_over_high: dist({ median: 0.93, mean: 0.92, p05: 0.8, p95: 1 }), after: [3].map(h => ({ h, move: dist({ binned: true }) })) },
    fixed_days: [3].map(h => ({ h, return: dist(), actual_minus: dist({ mean: -0.01, median: 0.002 }) })),
    hold: { return: dist(), actual_minus: dist({ mean: -0.09, median: -0.02 }) },
    worst: [{ instrument_id: "JP_1301", buy_date: "2025-03-03", sale_date: "2025-03-10", buy_price: 1000, sale_price: 850, return: -0.152, max_drawdown: -0.2, max_runup: 0.01, days: 5, first_stage: true, entry_score: 0.91 }],
    best: [{ instrument_id: "JP_7203", buy_date: "2025-04-01", sale_date: null, buy_price: 2500.55, sale_price: null, return: 0.8, max_drawdown: -0.03, max_runup: 0.9, days: 40, first_stage: false, entry_score: 0.77 }],
  },
};
const sides = {
  gains: { instruments: 3, sum: 4.25, top_1_sum: 3, top_5_sum: 4.25, top_10_sum: 4.25, effective: 1.788 },
  losses: { instruments: 4, sum: 2.5, top_1_sum: 1, top_5_sum: 2.5, top_10_sum: 2.5, effective: 3.333 },
  net: 1.75, gain_to_loss: 1.7,
  tails: [{ times: 3, gains: { instruments: 1, sum: 3 }, losses: { instruments: 2, sum: 1.75 }, net_instruments: -1, net: 1.25 }],
};
const nameOf = (id: string) => `Acme ${id}`;

it("reads the grade as it did in Japanese", () => {
  render(<GradePanel grade={grade} nameOf={nameOf} onPick={() => undefined} />);
  const panel = screen.getByRole("region", { name: "EntryとExitの成績" });
  expect(panel.textContent).toContain("Entryが成立した日 2,500（母集団の日 100,000 の 3%、銘柄 400）。 保有中かどうか");
  expect(panel.textContent).toContain("この定義が買った取引 300（売り切り 280、保有中 20、うち一部売りあり 40）。 同じ買いに");
  expect(within(panel).getByRole("row", { name: /^5日/ })).toBeTruthy();
  expect(panel.textContent).toContain("2025-03-10（一部売りあり）");
  expect(panel.textContent).toContain("保有中");
});

it("reads the grade in English, with no Japanese and no key showing through", () => {
  setLang("en");
  const { container } = render(<GradePanel grade={grade} nameOf={nameOf} onPick={() => undefined} />);
  const panel = screen.getByRole("region", { name: "Entry and Exit grades" });
  expect(panel.textContent).toContain("Days the Entry held: 2,500 (3% of the 100,000 days in the population; 400 instruments).");
  expect(panel.textContent).toContain("Trades this definition bought: 300 (280 closed out, 20 still held, of which 40 had a partial sale).");
  expect(within(panel).getByRole("row", { name: /^1 day/ })).toBeTruthy();
  expect(within(panel).getByRole("row", { name: /^5 days/ })).toBeTruthy();
  expect(within(panel).getByRole("row", { name: /^Sell at the open 3 trading days after/ })).toBeTruthy();
  expect(panel.textContent).toContain("2025-03-10 (partial sale)");
  expect(panel.textContent).toContain("Held");
  expect(panel.textContent).toContain("2,500.6");
  expect(panel.textContent).toContain("approximated by the middle of bins");
  expect(container.textContent).not.toMatch(written);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("reads the two sides of E in both languages", () => {
  const ja = render(<ESides sides={sides} />);
  const head = screen.getByRole("region", { name: "勝ち側と負け側" });
  expect(head.textContent).toContain("増えた銘柄 3（増えた分の和 +425%）");
  expect(head.textContent).toContain("増えた分 ÷ 減った分 1.70倍");
  expect(head.textContent).toContain("1.8銘柄ぶん");
  expect(ja.container.querySelector("li")!.getAttribute("title")).toBe("×0.33 以下 2銘柄（−175%）・×3 以上 1銘柄（+300%）・差 −1銘柄（+125%）");
  expect(ja.container.querySelector(".e-sides-net")!.textContent).toBe("差 −1・+125%");
  cleanup();
  setLang("en");
  const en = render(<ESides sides={sides} />);
  const text = en.container.textContent ?? "";
  expect(text).toContain("Instruments that grew 3 (sum of the gains +425%)");
  expect(text).toContain("Instruments that fell 4 (sum of the losses −250%)");
  expect(text).toContain("Gains ÷ losses ×1.70");
  expect(text).toContain("1.8 instruments' worth");
  expect(en.container.querySelector("li")!.getAttribute("title")).toBe("Instruments at ×0.33 or less: 2 (−175%) · at ×3 or more: 1 (+300%) · net −1 (+125%)");
  expect(en.container.querySelector(".e-sides-net")!.textContent).toBe("net −1 · +125%");
  expect(en.container.querySelector(".e-sides-count")!.textContent).toBe("2 (−175%)");
  expect(text).not.toMatch(written);
  // The 「?」 beside the heading names the handbook's glossary entry, which is in Japanese (the glossary is not translated yet).
  const labelled = [...en.container.querySelectorAll("[aria-label], [title]")].filter(e => !e.closest(".term, .e-sides-head"));
  expect(labelled.filter(e => written.test(e.getAttribute("aria-label") ?? "") || written.test(e.getAttribute("title") ?? ""))).toEqual([]);
  expect(rawKeysIn(text)).toEqual([]);
});
