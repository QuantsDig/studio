// The note that says why an instrument was in the population on no day (旧番号 2033): its sentences read in both languages.
import { afterEach, expect, it } from "vitest";
import { setLang } from "./i18n";
import { outsideNote } from "./InstrumentTrace";

afterEach(() => setLang("ja"));
const written = /[\u3040-\u30ff\u3400-\u9fff]/;

it("keeps the Japanese sentences as they were", () => {
  expect(outsideNote(undefined)).toBe("この銘柄は期間中ずっと母集団の外です（ETF・REITなど内国株でない、または期間に上場していない）。式の値も売買もありません。");
  expect(outsideNote({ MARKET_NOT_SELECTED: 40 })).toContain("このStrategyの母集団に入っていません");
  expect(outsideNote({ PRICE_OUTSIDE_BAND: 40 })).toContain("価格帯の外で、母集団に入りません");
  expect(outsideNote({ MARKET_NOT_SELECTED: 30, PRICE_OUTSIDE_BAND: 1200 })).toMatch(/理由は日によって違います（.* 1,200日、.* 30日）/);
});

it("says each case in English, with the reasons and their days", () => {
  setLang("en");
  expect(outsideNote(undefined)).toMatch(/^This instrument is outside the population for the whole period/);
  expect(outsideNote({ MARKET_NOT_SELECTED: 40 })).toMatch(/outside this Strategy's population for the whole period/);
  expect(outsideNote({ PRICE_OUTSIDE_BAND: 40 })).toMatch(/outside the price band the Strategy specifies/);
  const mixed = outsideNote({ MARKET_NOT_SELECTED: 30, PRICE_OUTSIDE_BAND: 1200 });
  expect(mixed).toMatch(/in the population on no day of the period\. The reason differs by day \(.*: 1,200 days; .*: 30 days\)\./);
  for (const text of [outsideNote(undefined), outsideNote({ MARKET_NOT_SELECTED: 40 }), outsideNote({ PRICE_OUTSIDE_BAND: 40 }), mixed]) expect(written.test(text)).toBe(false);
});
