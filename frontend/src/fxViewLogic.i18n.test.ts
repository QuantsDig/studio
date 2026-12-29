// The words the currency and crypto screens share (旧番号 2033): the names of the frames and ranges and the totals' line, in both languages.
import { afterEach, expect, it } from "vitest";
import { setLang } from "./i18n";
import { FRAMES, FX_FRAMES, RANGES, SECOND_FRAMES, frameOf, summaryText } from "./fxViewLogic";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => setLang("ja"));

it("reads the same as before in Japanese", () => {
  expect(FRAMES.map(f => f.label)).toEqual(["1分", "5分", "15分", "1時間", "4時間", "日足"]);
  expect(SECOND_FRAMES.map(f => f.label)).toEqual(["1秒", "5秒", "15秒", "30秒"]);
  expect(RANGES.map(r => r.label)).toEqual(["1日", "1週", "1か月", "3か月", "1年", "全期間"]);
  expect(FX_FRAMES.m15).toBe("15分足");
  expect(summaryText({ n: 1234, winRate: 0.456, pips: 9.7, avg: -0.565 })).toBe("1,234回・勝率 45.6%・合計 +9.7 pips・1回平均 −0.565 pips");
});

it("reads in English with no Japanese, and follows the language at once", () => {
  setLang("en");
  expect(FRAMES.map(f => f.label)).toEqual(["1m", "5m", "15m", "1h", "4h", "1D"]);
  expect(SECOND_FRAMES.map(f => f.label)).toEqual(["1s", "5s", "15s", "30s"]);
  expect(frameOf("h1").label).toBe("1h");
  expect(RANGES.map(r => r.label)).toEqual(["1 day", "1 week", "1 month", "3 months", "1 year", "All"]);
  expect(FX_FRAMES.h4).toBe("4-hour bars");
  expect(summaryText({ n: 1234, winRate: 0.456, pips: 9.7, avg: -0.565 })).toBe("1,234 trades · win rate 45.6% · total +9.7 pips · average −0.565 pips per trade");
  expect(summaryText({ n: 1, winRate: 1, pips: 3, avg: 3 }, "JPY")).toBe("1 trade · win rate 100.0% · total +3 JPY · average +3 JPY per trade");
  for (const l of [...FRAMES, ...SECOND_FRAMES, ...RANGES].map(x => x.label)) expect(l).not.toMatch(written);
  setLang("ja");
  expect(frameOf("h1").label).toBe("1時間");
});
