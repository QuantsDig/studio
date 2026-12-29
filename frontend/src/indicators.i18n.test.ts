// The names, helps and labels of the lines and panes a chart can lay over its candles (旧番号 2141), read in both languages: the catalog, the look's
// rows and band words, the kinds of line, and the names of the series each indicator draws.
import { afterEach, expect, it } from "vitest";
import { DASHES, INDICATORS, linesOf, type Overlay } from "./indicators";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => setLang("ja"));

const n = 120;
const t = Array.from({ length: n }, (_, i) => Date.UTC(2026, 0, 5) + i * 3_600_000);
const c = Array.from({ length: n }, (_, i) => 150 + Math.sin(i / 5) * 2 + i * 0.01);
const ohlc = [c.map(x => x - 0.1), c.map(x => x + 0.4), c.map(x => x - 0.4), c];
const spread = c.map((_, i) => 0.2 + (i % 7) * 0.1);
const allOn = (): Overlay => Object.fromEntries(INDICATORS.map(d => [d.id, { on: true, p: d.params.map(p => p.value) }]));

/** Every word the catalog shows for an indicator. */
const wordsOf = () => INDICATORS.flatMap(d => [d.name, d.help, ...d.params.map(p => p.label), ...(d.rows ?? []).map(r => r.label), ...(d.fill ? Object.values(d.fill.words) : [])]);

it("keeps the Japanese words of the catalog as they were", () => {
  const by = (id: string) => INDICATORS.find(d => d.id === id)!;
  expect(by("bb").name).toBe("ボリンジャーバンド");
  expect(by("bb").params.map(p => p.label)).toEqual(["本数", "σ（1本目）", "σ（2本目）", "σ（3本目）"]);
  expect(by("bb").rows!.map(r => r.label)).toEqual(["中心線", "σ（1本目）", "σ（2本目）", "σ（3本目）"]);
  expect(by("bb").fill!.words).toMatchObject({ on: "帯を塗る", range: "帯の範囲", colour: "帯の色", opacity: "帯の濃さ（%）" });
  expect(by("ichimoku").rows!.map(r => r.label)).toEqual(["転換線", "基準線", "先行1", "先行2", "遅行"]);
  expect(by("spread").help).toContain("足の終値の ASK − BID（pips）");
  expect(DASHES.map(d => d.label)).toEqual(["実線", "破線", "点線"]);
  const series = linesOf(t, ohlc, allOn(), false, spread).flatMap(l => l.drawn.series.map(s => s.label));
  expect(series).toContain("BB中心20");
  expect(series).toContain("KC上");
  expect(series).toContain("スプレッド(pips)");
});

it("reads every name, help, parameter, row, band word, line kind and series name in English, with no Japanese and no key", () => {
  setLang("en");
  const words = [...wordsOf(), ...DASHES.map(d => d.label), ...linesOf(t, ohlc, allOn(), false, spread).flatMap(l => l.drawn.series.map(s => s.label))];
  expect(words.length).toBeGreaterThan(130);
  for (const w of words) { expect(written.test(w)).toBe(false); expect(w.length).toBeGreaterThan(0); }
  expect(rawKeysIn(words.join("\n"))).toEqual([]);
  const by = (id: string) => INDICATORS.find(d => d.id === id)!;
  expect(by("bb").name).toBe("Bollinger Bands");
  expect(by("bb").params.map(p => p.label)).toEqual(["Bars", "σ (1st)", "σ (2nd)", "σ (3rd)"]);
  expect(by("ichimoku").rows!.map(r => r.label)).toEqual(["Conversion line", "Base line", "Leading 1", "Leading 2", "Lagging"]);
  expect(by("ichimoku").fill!.words.opacity).toBe("Cloud opacity (%)");
  expect(DASHES.map(d => d.label)).toEqual(["Solid", "Dashed", "Dotted"]);
  const series = linesOf(t, ohlc, allOn(), false, spread).flatMap(l => l.drawn.series.map(s => s.label));
  expect(series).toEqual(expect.arrayContaining(["BB mid 20", "KC mid 20", "KC upper", "KC lower", "DC upper 20", "DC lower 20", "Histogram", "Signal", "Conversion line", "Spread (pips)"]));
});
