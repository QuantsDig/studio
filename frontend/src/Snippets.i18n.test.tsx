// The chart examples of the edit screen (scriptSnippets.ts), read in English (旧番号 1449): the button names, the hover text, the note after an
// insertion, and the legend names the snippet writes into the script (the script is the person's: it is written in the language of the screen).
import { cleanup } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { SNIPPETS, insertSnippet, snippetNote, snippetOf, snippetText } from "./scriptSnippets";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); });
const script = "import primary jquants.equity.daily as s\nentry(s.adj_close > 1)\nexit(s.adj_close < 1)\n";

it("names the four examples in English with no Japanese left and no key showing", () => {
  expect(SNIPPETS.map(s => s.label)).toEqual(["MACD", "RSI", "ボリンジャーバンド", "移動平均（25・75・200日）"]);
  setLang("en");
  expect(SNIPPETS.map(s => s.label)).toEqual(["MACD", "RSI", "Bollinger Bands", "Moving averages (25, 75, 200 days)"]);
  const all = SNIPPETS.map(s => `${s.label}|${s.detail}|${snippetText(s)}`).join("\n");
  expect(written.test(all)).toBe(false);
  expect(rawKeysIn(all)).toEqual([]);
  expect(snippetOf("bollinger").detail).toBe("The 20-day average over the price, with a band of 2σ above and below");
});

it("writes the legend names in the language of the screen, and says in English what the insertion did", () => {
  setLang("en");
  const first = insertSnippet(script, snippetOf("bollinger"));
  expect(first.script).toContain('@label "Middle line (moving average)"');
  expect(first.script).toContain('@label "Upper band"');
  expect(first.script).toContain('@comment "Period of the middle line, a moving average (bars)"\n$bb_bars:20');
  expect(written.test(first.script)).toBe(false);
  expect(snippetNote(snippetOf("bollinger"), first)).toBe("Added “Bollinger Bands” to the script (variables above entry, charts at the end).");
  const second = insertSnippet(first.script, snippetOf("bollinger"));
  expect(snippetNote(snippetOf("bollinger"), second)).toBe("Added “Bollinger Bands” to the script (variables above entry, charts at the end). A variable with the same name already existed, so _2 was added to the variable names.");
  setLang("ja");
  expect(insertSnippet(script, snippetOf("ma")).script).toContain('@label "短期の平均"');
  expect(snippetNote(snippetOf("ma"), { script: "", at: 0, suffix: "_2" })).toBe("「移動平均（25・75・200日）」をスクリプトに書き足しました（変数は entry の上、chart は末尾）。同じ名前の変数があったため、変数名の末尾に _2 を付けました。");
});
