import { expect, it } from "vitest";
import { SNIPPETS, insertSnippet, primaryAlias, snippetOf, snippetText, takenNames } from "./scriptSnippets";

const BASE = "import primary jquants.equity.daily as s\n\nliquid = s.volume > 0\n\nentry(liquid)\nexit(s.close > 1)\n";

it("writes the variables above entry and the charts at the end", () => {
  const { script, suffix } = insertSnippet(BASE, snippetOf("macd"));
  expect(suffix).toBeNull();
  expect(script).toBe([
    "import primary jquants.equity.daily as s",
    "",
    "liquid = s.volume > 0",
    "",
    '@comment "短いEMAの期間（本数）"',
    "$macd_fast_bars:12",
    '@comment "長いEMAの期間（本数）"',
    "$macd_slow_bars:26",
    '@comment "シグナル線の期間（本数）"',
    "$macd_signal_bars:9",
    "ema_fast = ema(s.adj_close, $macd_fast_bars, start=first)",
    "ema_slow = ema(s.adj_close, $macd_slow_bars, start=first)",
    "macd_line = ema_fast - ema_slow",
    "macd_signal = ema(macd_line, $macd_signal_bars, start=first)",
    "macd_hist = macd_line - macd_signal",
    "",
    "entry(liquid)",
    "exit(s.close > 1)",
    "",
    "chart(ema_fast, ema_slow)",
    "chart(macd_line, macd_signal, bars = macd_hist, hline = 0, pane = true)",
    "",
  ].join("\n"));
});

it("keeps the comment lines over entry with entry, and keeps the charts together", () => {
  const withComment = "import primary jquants.equity.daily as s\n# the buy\nentry()\nexit(s.close > 1)\nchart(s.close)\n";
  const first = insertSnippet(withComment, snippetOf("bollinger"));
  expect(first.script.indexOf("bb_mid")).toBeLessThan(first.script.indexOf("# the buy"));
  expect(first.script.split("\n").slice(first.script.split("\n").indexOf("# the buy"))).toEqual(["# the buy", "entry()", "exit(s.close > 1)", "chart(s.close)", "chart(bb_mid, bb_upper, bb_lower)", ""]);
  // The caret goes to the first inserted line.
  expect(first.script.slice(first.at).startsWith('@comment "中央線(移動平均)の期間（本数）"')).toBe(true);
});

it("reads the data through the script's own alias", () => {
  const script = "import primary jquants.equity.daily as d\nentry()\nexit(d.close > 1)\n";
  expect(primaryAlias(script)).toBe("d");
  const out = insertSnippet(script, snippetOf("macd")).script;
  expect(out).toContain("ema_fast = ema(d.adj_close, $macd_fast_bars, start=first)");
  expect(out).not.toMatch(/\bs\./);
});

it("gives all its variables one suffix when a name is taken, and does not touch the rest of the script", () => {
  const script = "import primary jquants.equity.daily as s\nmacd_line = s.close - s.open\nema_fast_2 = s.close\nentry(macd_line > 0)\nexit(s.close > 1)\n";
  expect([...takenNames(script)]).toEqual(expect.arrayContaining(["macd_line", "ema_fast_2", "s"]));
  const { script: out, suffix } = insertSnippet(script, snippetOf("macd"));
  // `_2` is taken by ema_fast_2, so the set takes `_3` together.
  expect(suffix).toBe("_3");
  // The parameters take the suffix with the variables, and what reads them reads the renamed ones.
  expect(out).toContain("$macd_signal_bars_3:9");
  expect(out).toContain("macd_signal_3 = ema(macd_line_3, $macd_signal_bars_3, start=first)");
  expect(out).not.toMatch(/\$macd_(fast|slow|signal)_bars(?!_3)/);
  expect(out).toContain("chart(macd_line_3, macd_signal_3, bars = macd_hist_3, hline = 0, pane = true)");
  expect(out).toContain("entry(macd_line > 0)");
  expect(out).toContain("macd_line = s.close - s.open\n");
});

it("writes into a script without entry, and into an empty one", () => {
  expect(insertSnippet("import primary jquants.equity.daily as s\n", snippetOf("rsi")).script.split("\n").slice(0, 3))
    .toEqual(["import primary jquants.equity.daily as s", "", '@comment "RSI(Wilder平均)の期間（本数）"']);
  const empty = insertSnippet("", snippetOf("rsi"));
  expect(empty.at).toBe(0);
  expect(empty.script.startsWith('@comment "RSI(Wilder平均)の期間（本数）"\n$rsi_bars:14\nrsi_change = ')).toBe(true);
  expect(empty.script.endsWith("pane = true)\n")).toBe(true);
});

it("shows the snippet as the script text, and every snippet's names stay clear of the reserved words", () => {
  expect(snippetText(snippetOf("rsi"))).toContain('@label "RSI"\nrsi_value = ');
  for (const snippet of SNIPPETS) {
    const taken = takenNames("");
    for (const v of snippet.variables) expect(taken.has(v.name), v.name).toBe(false);
    for (const p of snippet.parameters ?? []) expect(taken.has(p.name), p.name).toBe(false);
  }
  // The later stages of a staged sell are statements too (strategy.md 2.2, 旧番号 1545).
  for (const word of ["exit1", "exit2", "exit3", "exit4"]) expect(takenNames("").has(word), word).toBe(true);
});

it("writes the moving averages (25, 75, 200 days) as lines over the price", () => {
  const text = snippetText(snippetOf("ma"));
  expect(text).toContain('@label "中期の平均"\nma_mid = rolling_mean(s.adj_close, $ma_mid_bars)');
  expect(text).toContain("$ma_mid_bars:75");
  expect(text.endsWith("chart(ma_short, ma_mid, ma_long)")).toBe(true);
});

/** 旧番号 2127: a period is a parameter, so that changing it is one edit, and nothing the snippet writes says a number that is no longer the one in use. */
it("writes every period as a parameter, and names no number in what it labels or calls things", () => {
  for (const snippet of SNIPPETS) {
    const text = snippetText(snippet);
    expect(snippet.parameters?.length, snippet.id).toBeGreaterThan(0);
    // Every parameter is declared once with its comment, and read by name.
    for (const p of snippet.parameters ?? []) {
      expect(text, p.name).toContain(`@comment "${p.comment}"\n$${p.name}:${p.value}\n`);
      expect(text.split(`$${p.name}`).length - 1, p.name).toBeGreaterThanOrEqual(2);
    }
    // No period or multiple is written inside a line that reads the data, and no legend or name carries a number.
    const lines = text.split("\n");
    for (const line of lines.filter(l => /^[a-z_0-9]+ = /.test(l))) for (const p of snippet.parameters ?? []) expect(line, `${line} (${p.value})`).not.toMatch(new RegExp(`(?:, |^[a-z_0-9]+ = )${p.value}(?:[,)]| \\*)`));
    for (const line of lines.filter(l => l.startsWith("@label"))) expect(line, line).not.toMatch(/\d/);
    for (const v of snippet.variables) expect(v.name, v.name).not.toMatch(/\d/);
  }
  // Changing the period changes the one line the lines read, and the legend stays true.
  const text = snippetText(snippetOf("rsi")).replace("$rsi_bars:14", "$rsi_bars:7");
  expect(text).toContain("wilder_mean(max(rsi_change, 0), $rsi_bars, start=first)");
  expect(text).toContain('@label "RSI"');
});
