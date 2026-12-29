// The terrain of a value sweep (旧番号 2033): its words read in both languages, and no key shows through as text.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { FxVaryTerrain } from "./FxVaryTerrain";
import { varyRuns } from "./fxVaryLogic";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); });
const rows: number[][] = [];
for (const tp of [0.004, 0.008]) for (const sl of [0.001, 0.002]) for (const mb of [48, 96, 144]) rows.push([tp, sl, mb, 30, (tp * 1000 - sl * 3000) * (mb / 48) - 3]);
const runs = varyRuns({ columns: ["take_profit", "stop_loss", "max_bars", "trades", "sum_pips"], rows });
const texts = (root: HTMLElement) => [root.textContent ?? "", ...Array.from(root.querySelectorAll("[aria-label],[title]")).map(e => `${e.getAttribute("aria-label") ?? ""} ${e.getAttribute("title") ?? ""}`)].join("\n");

it("keeps the Japanese words of the screen as they were", () => {
  const { container } = render(<FxVaryTerrain data={runs} total={12} />);
  const text = texts(container);
  expect(text).toContain("試した数");
  expect(text).toContain("真上から");
  expect(text).toContain("高さの取り方");
  expect(text).toContain("面と等高線");
  expect(text).toContain("振った全部の分布");
  expect(text).toContain("12通り全部で並べています。");
  expect(text).toContain("この通りを選ぶ");
  expect(screen.getByRole("img", { name: /take_profitとstop_lossごとの/ })).toBeInTheDocument();
});

it("reads the whole screen in English, with no Japanese and no key showing through", () => {
  setLang("en");
  const { container } = render(<FxVaryTerrain data={runs} total={12} labels={{ take_profit: "Take profit width", stop_loss: "Stop loss width" }} />);
  let text = texts(container);
  for (const w of ["Runs tried", "/ 12 runs", "From above", "Across", "Depth", "How to take the height", "The run's own value", "Surface and contours", "Draw outliers at the limit", "Distribution of everything varied", "Median", "Bottom 5%", "Top 5%", "Largest", "Pick this run", "Take profit width (take_profit)", "Only runs with", "or more trades", "Runs whose total P/L is above 0", "Run with the largest height", "Drag to turn the 3D view"]) expect(text, w).toContain(w);
  expect(text).toContain("Fix max_bars at");
  expect(text).toMatch(/is lined up over all 12 runs tried\./);
  expect(text).toMatch(/Among the 4 runs drawn on this floor .*the largest .* is at /);
  expect(screen.getByRole("img", { name: /by Take profit width and Stop loss width \(\d+ runs\)/ })).toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("How to take the height", { selector: "select" }), { target: { value: "near" } });
  fireEvent.change(container.querySelector(".fx-vary-min")!, { target: { value: "5" } });
  text = texts(container);
  expect(text).toContain("(median of the neighbours)");
  expect(text).toContain("Neighbouring runs share many of their trades");
  expect(text).toMatch(/Showing \d+ of \d+ runs \(runs with fewer than 5 trades/);
  const clone = container.cloneNode(true) as HTMLElement;
  clone.querySelectorAll(".term").forEach(e => e.remove());
  expect(texts(clone)).not.toMatch(written);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});
