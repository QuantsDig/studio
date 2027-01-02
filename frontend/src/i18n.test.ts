// The words of the screen by language (旧番号 1449): the keys and the places of a translation, what falls back to Japanese, and the screens
// that have been moved whole holding no word written in code.
import { afterEach, expect, it } from "vitest";
import { en } from "./i18n/en";
import { ja } from "./i18n/ja";
import { dateTime, num } from "./i18n/fmt";
import { rawKeysIn } from "./i18n/rawKeys";
import { fill, getLang, placesOf, plural, setLang, t, type MessageKey } from "./i18n";
import { ago } from "./fxViewLogic";

afterEach(() => { setLang("ja"); localStorage.clear(); });

it("holds no English key that Japanese lacks, and the same {places} in both", () => {
  const keys = Object.keys(en) as MessageKey[];
  expect(keys.filter(k => !(k in ja))).toEqual([]);
  expect(keys.filter(k => placesOf(en[k]!).join() !== placesOf(ja[k]).join())).toEqual([]);
});

it("holds a key as `place.meaning`, and a text that is not empty", () => {
  for (const [key, text] of Object.entries(ja)) { expect(key).toMatch(/^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9]+)+$/); if (!key.endsWith(".join")) expect(text.length).toBeGreaterThan(0); }
});

it("writes Japanese by default and English where it has the text, and Japanese where it has not", () => {
  expect(getLang()).toBe("ja");
  expect(t("notfound.title")).toBe("このページはありません");
  setLang("en");
  expect(document.documentElement.lang).toBe("en");
  expect(localStorage.getItem("qrp.lang")).toBe("en");
  expect(t("notfound.title")).toBe("This page does not exist");
  delete (en as Record<string, string>)["notfound.home"];
  try { expect(t("notfound.home")).toBe("ホームへ"); } finally { en["notfound.home"] = "Back to home"; }
  setLang("ja");
  expect(document.documentElement.lang).toBe("ja");
});

it("puts the values in the places, and leaves a place with no value as it is", () => {
  expect(fill("{n}件・{name}", { n: 3, name: "BTC" })).toBe("3件・BTC");
  expect(fill("{n}件・{name}", { n: 3 })).toBe("3件・{name}");
  expect(placesOf("{b}と{a}と{b}")).toEqual(["a", "b"]);
});

it("keeps the time since as the screen wrote it in Japanese, and writes it in English", () => {
  expect([ago(5_000), ago(5 * 60_000), ago(3 * 3_600_000), ago(2 * 86_400_000)]).toEqual(["5秒", "5分", "3時間", "2日"]);
  setLang("en");
  expect([ago(5_000), ago(5 * 60_000), ago(3 * 3_600_000), ago(2 * 86_400_000)]).toEqual(["5s", "5min", "3h", "2d"]);
});

it("writes numbers, times and counts by the language", () => {
  expect(num(1234567.5)).toBe("1,234,567.5");
  expect(dateTime(Date.UTC(2026, 11, 27, 12, 30))).toBe("2026/12/27 21:30");
  setLang("en");
  expect(dateTime(Date.UTC(2026, 11, 27, 12, 30))).toBe("12/27/2026, 21:30");
  expect(plural(1, { one: "{n} trade", other: "{n} trades" })).toBe("1 trade");
  expect(plural(3, { one: "{n} trade", other: "{n} trades" })).toBe("3 trades");
  setLang("ja");
  expect(plural(3, { one: "{n} trade", other: "{n}件" })).toBe("3件");
});

// A screen that has been moved holds no word written in code: what a person reads comes from the words (`t`). Add a file here when its
// screen is moved whole; the comments are not the screen's words.
const MOVED = ["FxUnsettled.tsx", "Notify.tsx", "McpPanel.tsx", "Updates.tsx", "FxFollow.tsx", "CryptoTicks.tsx", "FxTicks.tsx", "FxKeep.tsx", "PartUses.tsx", "Parts.tsx", "CryptoView.tsx", "indicators.ts", "fxShapes.ts", "FxAutoMark.tsx", "scriptSnippets.ts", "FxView.tsx", "fxViewLogic.ts", "ScriptMarkets.tsx", "StrategyFacts.tsx", "NotAdvice.tsx", "handbookWeb.ts", "AssetCurves.ts", "FxVaryTerrain.tsx", "FxVaryRunner.tsx", "fxVaryRun.ts", "FxVaryPicked.tsx", "FxVarySlice.tsx", "FxVaryChecks.tsx", "FxVaryCharts.tsx", "FxVarySample.tsx", "varyText.ts", "FxVaryFindings.tsx", "InstrumentsSearch.tsx", "InstrumentsHold.tsx", "instrumentsSearchLogic.ts", "StockOptimize.tsx", "stockOptimizeQuery.ts", "NotFound.tsx", "WebMcpNotice.tsx", "Setup.tsx", "LanguageChoice.tsx", "StrategyChart.tsx", "chartWindow.tsx", "ChartMenu.tsx", "Modal.tsx", "Strategies.tsx", "Tasks.tsx", "AcquisitionPanel.tsx", "BojAcquisitionPanel.tsx", "App.tsx", "unlocks.ts", "HomeGuide.tsx", "FxSyntheticPanel.tsx",
  "strategyLabels.ts", "featureLabels.ts", "previewSupport.ts", "marginAccount.tsx", "tradeTotals.tsx", "MaxPositionsField.tsx", "ParameterName.tsx", "positionTables.tsx", "StrategyPreview.tsx",
  "StrategyRisk.tsx", "UnquotedPanel.tsx", "NamedUnits.tsx",
  "EarlierHomes.tsx", "StrategyDetails.tsx", "RuleTypePicker.tsx", "DataCheck.tsx", "EditSections.tsx", "ListDescription.tsx", "ScriptStructure.tsx", "InstrumentTrace.tsx", "GradePanel.tsx", "ESides.tsx", "QqlResult.tsx", "fxData.ts", "fxTrialChecks.ts", "FxMonthly.tsx"];
it("keeps the moved screens free of Japanese written in code", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const written = /[\u3040-\u30ff\u3400-\u9fff]/;
  for (const file of MOVED) {
    const lines = (readFileSync(`src/${file}`, "utf8") as string).split("\n")
      .filter((l: string) => written.test(l) && !/^\s*(\/\/|\*|\/\*|\{\/\*)/.test(l));
    expect(lines, file).toEqual([]);
  }
});

// A key is written out only where the compiler reads it as one: the first argument of `t`, or `keyOf(…)` (a table of titles, a map of
// states). A key in a plain string (a `provider: "setup.provider.boj"` in a field typed `string`) compiles, and the screen shows it as it
// is (旧番号 2017). The keys are found in what the screens write, not in what a test renders, so that it holds for a screen not yet drawn here.
async function screenSources(): Promise<[string, string][]> {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readdirSync, readFileSync } = await import("node:fs");
  return (readdirSync("src") as string[])
    .filter(f => /\.tsx?$/.test(f) && !/\.test\.|^harness-/.test(f))
    .map(f => [f, readFileSync(`src/${f}`, "utf8") as string]);
}

it("writes a key only as the first argument of t, or in keyOf(), and writes only keys that ja.ts has", async () => {
  const spaces = new Set(Object.keys(ja).map(k => k.split(".")[0]));
  const problems: string[] = [];
  for (const [file, text] of await screenSources()) {
    for (const m of text.matchAll(/(["'`])([a-z][a-zA-Z0-9]*(?:\.[a-zA-Z0-9]+)+)\1/g)) {
      const [, , key] = m;
      if (!spaces.has(key.split(".")[0])) continue;
      const line = text.slice(0, m.index).split("\n").length;
      if (!(key in ja)) problems.push(`${file}:${line} ${key} is not in ja.ts`);
      else if (!/\b(t|tn|say|keyOf)\(\s*$/.test(text.slice(0, m.index))) problems.push(`${file}:${line} ${key} is written as a plain string (use keyOf("…") or t("…"))`);
    }
  }
  expect(problems).toEqual([]);
});

it("has no key that no screen writes", async () => {
  const sources = (await screenSources()).map(([, text]) => text).join("\n");
  expect(Object.keys(ja).filter(key => !sources.includes(`"${key}"`))).toEqual([]);
});

it("keeps the area files of the dictionary apart from ja.ts and en.ts", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const own = (file: string) => new Set([...(readFileSync(`src/i18n/${file}`, "utf8") as string).matchAll(/^  "([a-z][a-zA-Z0-9]*(?:\.[a-zA-Z0-9]+)+)":/gm)].map(m => m[1]));
  const base = own("ja.ts"), fx = own("ja.fx.ts");
  // A key written in both files would be the later one silently (the spread is last).
  expect([...fx].filter(k => base.has(k))).toEqual([]);
  // Every key of the area's English is a key of its Japanese.
  expect([...own("en.fx.ts")].filter(k => !fx.has(k))).toEqual([]);
});

it("finds a key shown as it is in a text", () => {
  expect(rawKeysIn("Open setup.provider.boj now")).toEqual(["setup.provider.boj"]);
  expect(rawKeysIn("Bank of Japan")).toEqual([]);
});
