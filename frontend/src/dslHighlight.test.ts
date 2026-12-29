import { expect, it } from "vitest";
import { highlightJsonLine, highlightLine } from "./dslHighlight";

const KEYWORDS = new Set(["import", "as", "primary", "entry", "exit", "chart", "true"]);
const parts = (line: string) => highlightLine(line, KEYWORDS).map(t => `${t.cls.replace("dsl-tok-", "")}:${line.slice(t.from, t.to)}`);

it("colours keywords, parameters, strings, attributes, comments, numbers and the names called, and nothing else", () => {
  expect(parts("import primary jquants.equity.daily as s")).toEqual(["keyword:import", "keyword:primary", "keyword:as"]);
  expect(parts("$n: 20")).toEqual(["param:$n", "number:20"]);
  expect(parts("entry(score = rolling_mean(s.close, $n), threshold = 0.4)")).toEqual(["keyword:entry", "function:rolling_mean", "param:$n", "number:0.4"]);
  // A digit inside a name is the name's; a field called after a dot is not a function.
  expect(parts("ema20 = s.close + x.f(2)")).toEqual(["number:2"]);
  expect(parts("@comment \"短い # は文字列\"")).toEqual(["annotation:@comment", "string:\"短い # は文字列\""]);
  expect(parts("x = s.close  # entry は語ではなく注釈")).toEqual(["comment:# entry は語ではなく注釈"]);
  expect(parts("# $n と entry")).toEqual(["comment:# $n と entry"]);
});

it("leaves a field after a dot and an unknown word alone", () => {
  expect(parts("a = s.exit + mystery")).toEqual([]);
  // An `@` away from the start of a line is not an attribute.
  expect(parts("x = y @ 2")).toEqual(["number:2"]);
  expect(parts("  @color \"blue\"")).toEqual(["annotation:@color", "string:\"blue\""]);
});

it("colours an unfinished string up to the end of the line", () => {
  expect(parts("@comment \"書きかけ")).toEqual(["annotation:@comment", "string:\"書きかけ"]);
});

it("colours JSON: keys, strings, numbers and true・false・null", () => {
  const line = '  "kind": "fx_trial", "limit": -5e2, "on": true, "x": null, "s": "a\\"b"';
  expect(highlightJsonLine(line).map(t => `${t.cls.replace("dsl-tok-", "")}:${line.slice(t.from, t.to)}`)).toEqual([
    'key:"kind"', 'string:"fx_trial"', 'key:"limit"', "number:-5e2", 'key:"on"', "literal:true", 'key:"x"', "literal:null", 'key:"s"', 'string:"a\\"b"',
  ]);
});
