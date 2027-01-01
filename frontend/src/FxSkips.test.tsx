import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { SkipsList, WHY, skipWhy, skipsOf } from "./FxSkips";
import type { FxAutoBook } from "./api";
import { setLang } from "./i18n";

afterEach(() => { cleanup(); setLang("ja"); });
// @ts-expect-error node:fs has no types here
const fs: { readFileSync: (path: string, enc: string) => string } = await import("node:fs");
const JAPANESE = /[\u3040-\u30fa\u30fc-\u30ff\u3400-\u9fff]/;

const book: FxAutoBook = {
  account: "a1", standing: [], day: "2027-01-01",
  signals: [
    { id: "g1", pair: "USD_JPY", strategy: { id: "s47", version: 4 }, side: "BUY", decided: 1_800_000_000_000 },
    { id: "g2", pair: "EUR_JPY", strategy: { id: "s47", version: 4 }, side: "SELL", decided: 1_800_000_100_000 },
  ],
  skips: [{ id: "g1", reason: "BEFORE_START_FILLS_PARTIAL", at: 1_800_000_001_000 }, { id: "g2", reason: "MADE_UP_LATER", at: 1_800_000_101_000 }, { id: "gone", reason: "HELD", at: 1_800_000_102_000 }],
};

it("joins a skip to its signal, latest first, and leaves out a skip whose signal is not in the answer", () => {
  const list = skipsOf("a1", book);
  expect(list.map(k => [k.pair, k.reason])).toEqual([["EUR_JPY", "MADE_UP_LATER"], ["USD_JPY", "BEFORE_START_FILLS_PARTIAL"]]);
  expect(skipsOf("a1", { account: "a1", standing: [] })).toEqual([]);
});

it("says each reason in a sentence, in both languages, and a reason it has no sentence for by its word", () => {
  const list = skipsOf("a1", book);
  render(<SkipsList skips={list} pairText={p => p.replace("_", "/")} />);
  expect(screen.getByText(/USD\/JPY・s47 版4・買い: QuantsDig を起動する前に決まった合図です。取引先の直近1日の約定を全部は読めなかった/)).toBeTruthy();
  expect(screen.getByText(/EUR\/JPY・s47 版4・売り: 理由の語は MADE_UP_LATER です。/)).toBeTruthy();
  expect(screen.getByText(/全自動が見送った合図（2027-01-01・UTC の日。2件）/)).toBeTruthy();
  cleanup(); setLang("en");
  const { container } = render(<SkipsList skips={list} pairText={p => p.replace("_", "/")} />);
  expect(container.textContent).toContain("Buy: The signal was decided before QuantsDig started. The fills of the last day");
  expect(container.textContent).not.toMatch(JAPANESE);
});

it("shows nothing with no skip, and the latest three with the count of the rest", () => {
  const { container } = render(<SkipsList skips={[]} pairText={p => p} />);
  expect(container.textContent).toBe("");
  cleanup();
  const many = Array.from({ length: 7 }, (_, i) => ({ account: "a1", at: 1_800_000_000_000 + i * 60_000, pair: "USD_JPY", strategy: { id: "s47", version: 4 }, side: "BUY" as const, reason: "HELD", day: "2027-01-01" }));
  const r = render(<SkipsList skips={many} pairText={p => p} />);
  expect(r.container.querySelectorAll("li")).toHaveLength(3);
  expect(r.container.textContent).toContain("ほか 4 件は、記録にあります。");
});

it("has a sentence for every reason the Service writes as a skip (fx_auto.rs)", () => {
  const src = fs.readFileSync("../crates/qrp-cli/src/fx_auto.rs", "utf8");
  const found = new Set<string>();
  for (const m of src.matchAll(/(?:skip|Skip)\("([A-Z_]+)"\)/g)) found.add(m[1]);
  for (const m of src.matchAll(/Some\("(NO_RATE|RATE_OLD|SPREAD_WIDE)"\)/g)) found.add(m[1]);
  found.add("LATE");
  // The reasons of the comparison with the broker are written in fx_orders_behind.rs (the ledger check, and the signals decided before the start).
  const behind = fs.readFileSync("../crates/qrp-cli/src/fx_orders_behind.rs", "utf8");
  for (const m of behind.matchAll(/Before::Skip\("([A-Z_]+)"\)/g)) found.add(m[1]);
  for (const m of behind.matchAll(/\("(LEDGER_BEHIND|LEDGER_CHECK_UNREAD)", /g)) found.add(m[1]);
  for (const r of ["LEDGER_BEHIND", "LEDGER_CHECK_UNREAD", "BEFORE_START_LONG_AGO", "BEFORE_START_FILLS_PARTIAL"]) expect(found.has(r), `${r} is no longer written where this test reads it`).toBe(true);
  expect(found.has("BEFORE_START"), "BEFORE_START was split in two").toBe(false);
  expect(found.size, "fx_auto.rs no longer has the skip reasons where this test reads them").toBeGreaterThan(15);
  expect([...found].filter(r => !(r in WHY)), "a reason the Service writes has no sentence on the screen").toEqual([]);
  for (const r of Object.keys(WHY)) expect(skipWhy(r), r).not.toMatch(/^理由の語は/);
});
