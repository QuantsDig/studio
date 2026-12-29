// The screen's write-back, round trip (engine bug classification B, 2026-12-24; 旧番号 1438・旧番号 1426・旧番号 1443・旧番号 1423・旧番号 406・旧番号 1019・旧番号 1130):
// a value chosen on the screen → the text written into the script (or the query sent) → what the engine reads it as → what the
// screen says back. Each case is drawn from a fixed seed over the combinations (the declaration's kind, how it was written, the
// size and sign of the value), so a write-back that changes a kind, a digit or a key the Service refuses fails here.
//
// The engine's own reading is not rebuilt here: the cases this file writes go to `fixtures/writeback-roundtrip.json`, and the
// Rust test `crates/qrp-dsl/tests/screen_writeback.rs` compiles each script with the engine and checks the kind and the value
// the screen said. When the write-back changes on purpose, write the fixture again:
//   UPDATE_WRITEBACK_FIXTURE=1 npx vitest run src/writebackRoundtrip.test.ts
import { expect, it } from "vitest";
import { settledCurve } from "./AssetCurves";
import type { EquityPoint, FillRow, Parameter } from "./api";
import { trialOfRun } from "./fxVaryLogic";
import { applyChanges } from "./fxVaryRun";
import { applyParameters, topValues, type OptimizeTerms } from "./stockOptimizeQuery";

// @ts-expect-error node:fs has no types here
const fs: { readFileSync: (path: string, enc: string) => string; writeFileSync: (path: string, text: string) => void } = await import("node:fs");
const env = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env ?? {};

/** A small fixed-seed generator (mulberry32): the same cases every run. */
function random(seed: number) {
  let a = seed >>> 0;
  const next = () => { a = (a + 0x6d2b79f5) >>> 0; let t = a; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
  const pick = <T,>(xs: readonly T[]) => xs[Math.floor(next() * xs.length)];
  return { next, pick };
}

/** The values a vary can bring: whole and not, small and large, both signs (the sizes that broke: 7 digits and more, 100,000 and more). */
function valueOf(r: ReturnType<typeof random>, whole: boolean): number {
  const scale = r.pick([1, 10, 1e3, 1e5, 1e6, 1e7, 1e9, 1e12, 1e15]);
  const sign = r.next() < 0.2 ? -1 : 1;
  if (whole) return sign * Math.floor(r.next() * scale);
  const v = r.pick([() => Math.floor(r.next() * scale), () => r.next() * scale, () => Math.floor(r.next() * scale) + r.pick([0.5, 0.37, 0.09, 0.001]), () => r.next() / scale])();
  return sign * v;
}

/** How a declaration's value is written in a script, by the kind the engine gives it (dsl.md: digits alone are an Int). */
const WRITTEN = { Int: ["20", "-3", "0", "301910595"], Number: ["0.5", "9.0", "-1.25", "1079120.37", ".5", "1e3", "2.5e-4"] } as const;

/**
 * The engine's word for a value written as a declaration (syntax.rs is_int_text / is_number_text, by their pattern): read here only
 * to say which side a case is on; the fixture's Rust test reads the same text with the engine itself.
 */
const kindOfText = (text: string) => /^-?(0|[1-9]\d*)$/.test(text) ? "Int" : /^-?((0|[1-9]\d*)(\.\d*)?|\.\d+)([eE][+-]?\d+)?$/.test(text) ? "Number" : "none";

type Case = { via: "stock" | "fx"; kinds: "known" | "unknown"; script: string; name: string; kind: "Int" | "Number"; chosen: number; written: string; said: string };

function cases(): Case[] {
  const r = random(20261224);
  const out: Case[] = [];
  for (let i = 0; i < 400; i++) {
    const kind = r.pick(["Int", "Number"] as const);
    const before = r.pick(WRITTEN[kind]);
    const known = r.next() < 0.5;
    const via = r.pick(["stock", "fx"] as const);
    // A vary of an Int moves it by whole steps; of a Number, by any (an Int given a part is 旧番号 1423's case: it is written whole).
    const chosen = valueOf(r, kind === "Int" ? r.next() < 0.9 : r.next() < 0.4);
    const script = `$w: ${before}\n$other: 7\ninput primary c: equity_bar\nc.close > $w & c.close > $other`;
    const kinds = known ? { w: kind, other: "Int" } : {};
    const out1 = via === "stock" ? applyParameters(script, { w: chosen }, kinds) : applyChanges(script, [{ text: before, value: chosen, name: "w" }], kinds);
    const line = out1.script.split("\n")[0];
    const written = /^\$w: (\S+)$/.exec(line)?.[1] ?? `<the line became ${line}>`;
    const said = via === "stock" ? (out1.written as Record<string, string>).w : (out1.written as Record<string, string>).$w;
    out.push({ via, kinds: known ? "known" : "unknown", script: out1.script, name: "w", kind, chosen, written, said });
  }
  return out;
}

// Paths from frontend/, where check.sh and npx vitest run.
const fixture = "src/fixtures/writeback-roundtrip.json";

it("writes each value chosen as a value of the same kind, the value itself, and says what it wrote (旧番号 1438・旧番号 1426・旧番号 1443・旧番号 1423)", () => {
  for (const c of cases()) {
    const where = JSON.stringify(c);
    // The rest of the line and the other lines are as they were.
    expect(c.script.split("\n").slice(1).join("\n"), where).toBe("$other: 7\ninput primary c: equity_bar\nc.close > $w & c.close > $other");
    // The kind stays (an Int is not made a Number, nor a Number an Int: 旧番号 1438).
    expect(kindOfText(c.written), where).toBe(c.kind);
    // The value: an Int the whole number nearest the value chosen, all its digits (旧番号 1426); a Number the value to 6 digits at
    // least, and every digit of a whole value.
    const back = Number(c.written);
    if (c.kind === "Int") expect(back, where).toBe(Math.round(c.chosen) || 0);
    else if (Number.isInteger(c.chosen)) expect(back, where).toBe(c.chosen + 0);
    // 6 significant digits, or two places after the whole part when that is more (1079120.37 stays, not 1079120.0), up to 15.
    else expect(Math.abs(back - c.chosen), where).toBeLessThanOrEqual(Math.max(Math.min(Math.abs(c.chosen) * 5e-6, 0.005), Math.abs(c.chosen) * 5e-15) * (1 + 1e-9) + 1e-12);
    // What the screen says is what it wrote (旧番号 1443・旧番号 1423), not the value before.
    expect(c.said, where).toBe(c.written);
  }
});

it("keeps the cases the engine reads in the fixture (crates/qrp-dsl/tests/screen_writeback.rs)", () => {
  const now = `[\n${cases().map(({ via, kinds, script, name, kind, written }) => JSON.stringify({ via, kinds, script, name, kind, written })).join(",\n")}\n]\n`;
  if (env.UPDATE_WRITEBACK_FIXTURE) fs.writeFileSync(fixture, now);
  expect(fs.readFileSync(fixture, "utf8"), "the write-back changed: write the fixture again (see the head of this file)").toBe(now);
});

/** The keys the Service's fx_trial takes, read from its source (fx_trial.rs `compile`, `only_keys(…, "fx_trial")`). */
function serviceTrialKeys(): string[] {
  const source = fs.readFileSync("../crates/qrp-qql/src/fx_trial.rs", "utf8");
  const at = source.indexOf("pub fn compile(query: &Value) -> Result<FxTrial, QqlError>");
  const m = /only_keys\(\s*object,\s*&\[([^\]]*)\],\s*"fx_trial",?\s*\)/.exec(source.slice(at));
  expect(m, "fx_trial.rs no longer lists its keys where this test reads them").not.toBeNull();
  return [...m![1].matchAll(/"([a-z_]+)"/g)].map(x => x[1]);
}

it("sends one run of a vary to fx_trial with only the keys fx_trial takes, whatever the vary's query holds (旧番号 1019)", () => {
  const takes = new Set(serviceTrialKeys());
  expect(takes.has("long") && takes.has("short")).toBe(true);
  const r = random(1019);
  // The keys of fx_trial_vary alone, and the ones おまかせ adds (qql.md 2.11c), with the trial's own.
  const varyOnly = ["vary", "narrow", "hold", "effects", "daily", "auto", "search", "sample", "seed", "by", "refine", "roll", "chance", "tried_before", "runs"];
  const trial = ["asset", "frame", "from", "to", "slippage_bps", "commission_rate", "spread_bps", "carry_bps_per_day", "hours", "until", "trade_stats", "horizons", "stop_first", "strategy"];
  for (let i = 0; i < 200; i++) {
    const query: Record<string, unknown> = { kind: "fx_trial_vary", let: { w: "$w" }, long: { entry: "c.close > $w", exit: "c.close < $w", stop_loss: "$w" }, short: null };
    for (const k of [...varyOnly, ...trial]) if (r.next() < 0.5) query[k] = k === "hours" ? { entry_jst: ["09:00", "$h"] } : k === "vary" ? [{ name: "w", from: 1, to: 9 }] : 1;
    const sent = trialOfRun(query, ["w", "h"], [5, 600]);
    for (const k of Object.keys(sent)) expect(takes.has(k), `${k} (from ${JSON.stringify(Object.keys(query))})`).toBe(true);
    expect(sent.kind).toBe("fx_trial");
  }
});

it("checks a vary's history at the top of each range moved, whichever way the range is typed (旧番号 1130)", () => {
  const r = random(1130);
  for (let i = 0; i < 200; i++) {
    const parameters: Parameter[] = ["a", "b", "c"].map(name => {
      const kind = r.pick(["Int", "Number"] as const);
      const ranged = r.next() < 0.5;
      const lo = kind === "Int" ? 1 + Math.floor(r.next() * 50) : +(r.next() * 5).toFixed(2), hi = kind === "Int" ? lo + 1 + Math.floor(r.next() * 200) : +(lo + r.next() * 5 + 0.01).toFixed(2);
      return { name, kind, default: lo, ...(ranged ? { range: { from: lo, to: hi } } : {}) } as Parameter;
    });
    const what = r.pick(["auto", "chosen", "own"] as const);
    const names = parameters.filter(() => r.next() < 0.7).map(p => p.name);
    const ranges: OptimizeTerms["ranges"] = {};
    for (const n of names) { const a = r.next() * 300, b = r.next() * 300; ranges[n] = { from: String(+a.toFixed(1)), to: String(+b.toFixed(1)) }; }
    const values = Object.fromEntries(parameters.map(p => [p.name, p.default as number]));
    const top = topValues({ what, names, ranges }, parameters, values);
    for (const [name, v] of Object.entries(top)) {
      const p = parameters.find(x => x.name === name)!;
      const range = what === "own" && ranges[name] ? ranges[name] : p.range ? { from: String(p.range.from), to: String(p.range.to) } : undefined;
      if (!range) continue; // half to twice: rangeOf's own test
      const want = Math.max(Number(range.from), Number(range.to));
      expect(v, JSON.stringify({ what, name, range })).toBe(p.kind === "Int" ? Math.round(want) : want);
    }
  }
});

it("draws the engine's book as the line without the unrealized gain, through splits as the engine kept them (旧番号 406)", () => {
  const r = random(406);
  for (let i = 0; i < 100; i++) {
    const days = Array.from({ length: 30 }, (_, k) => `2025-01-${String(k + 1).padStart(2, "0")}`);
    let book = 1_000_000;
    // A split or a consolidation moves the shares without a fill: the engine's book carries it, a ledger rebuilt from fills does not.
    const curve: EquityPoint[] = days.map(d => { book += r.next() < 0.3 ? Math.round((r.next() - 0.5) * 50_000) : 0; return { as_of: `${d}T15:00:00+09:00`, cash: book * 0.4, equity: book * (1 + (r.next() - 0.5) * 0.1), book }; });
    const fills: FillRow[] = days.filter(() => r.next() < 0.3).map((d, k) => ({ order_id: k, instrument_id: "JP_DG0001", fill_time: `${d}T09:00:00+09:00`, quantity: r.next() < 0.5 ? -100 : 100, price: 1000, cost: 10 }));
    const line = settledCurve(curve, fills, 1_000_000, curve[curve.length - 1].cash, 1);
    expect(line?.points.map(p => p.value)).toEqual(curve.map(p => p.book));
  }
});
