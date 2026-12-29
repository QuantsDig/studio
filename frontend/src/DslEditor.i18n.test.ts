import { afterEach, expect, it } from "vitest";
import { completions } from "./DslEditor";
import { setLang } from "./i18n";
import type { Help } from "./api";

afterEach(() => { setLang("ja"); localStorage.clear(); });

const help = {
  interfaces: [{ interface_id: "equity_bar", asset_id: "jquants.equity.daily", label: "bars", fields: [{ name: "close", label: "close", unit: "Price<JPY>" }] }],
  keywords: [], functions: [], features: [{ name: "my_feature", description: "", parameters: [{ name: "n", default: 5 }], inputs: [] }], position: [],
} as unknown as Help;
const japanese = /[\u3000-\u30ff\u3400-\u9fff\uff00-\uffef]/;
const scope = { script: true, position: true };

it("writes the descriptions the screen itself gives (kinds of candidates, attributes, colours, hindsight) in the language chosen", () => {
  const sources: [string, string][] = [
    ["@", "@"], ["@color ", "@color \""], ["pri", "pri"], ["x = 1\nentry = x > 0\nchart(he", "chart(he"], ["x = 1\nentry = 1\nchart(x, pane=t", "chart(x, pane=t"],
  ];
  setLang("en");
  const details: string[] = [];
  for (const [source] of sources) for (const caret of [source.length]) details.push(...completions(source, caret, help, "", scope).items.map(i => i.detail ?? ""));
  details.push(...completions("a = 1\nentry = a > 0\nchart(a", 2, help, "", scope).items.map(i => i.detail ?? ""));
  details.push(...completions("input c: equity_bar\nx = 1\ny = c", "input c: equity_bar\nx = 1\ny = c".length, help, "", scope).items.map(i => i.detail ?? ""));
  details.push(...completions("input c: equity_bar\nxa = 1\ny = x", "input c: equity_bar\nxa = 1\ny = x".length, help, "", scope).items.map(i => i.detail ?? ""));
  details.push(...completions("input c: equity_bar\nx = 1\ny = my", "input c: equity_bar\nx = 1\ny = my".length, help, "", scope).items.map(i => i.detail ?? ""));
  expect(details.length).toBeGreaterThan(4);
  expect(details.filter(d => japanese.test(d))).toEqual([]);
  setLang("ja");
  expect(completions("xa = 1\ny = x", 12, help, "", scope).items.map(i => i.detail)).toContain("変数");
});
