import { expect, it } from "vitest";
import { GUARD_WORDS, guardWords } from "./FxLedger";
import { LEDGER_UNREAD_WORDS, wordsOf } from "./FxOrderTicket";
import { setLang } from "./i18n";
import { ja } from "./i18n/ja";

// @ts-expect-error node:fs has no types here
const fs: { readFileSync: (path: string, enc: string) => string } = await import("node:fs");

// The screen says the Service's sentence for a ledger it could not read in English, by finding the sentence in the plan's words (wordsOf).
// If the Service's sentence changes alone, the English screen would fall back to Japanese without a sound: this reads the sentence and the
// mark off the Service's source (crates/qrp-cli/src/fx_orders.rs) and fails when the screen's copy is not the same.
const source = () => fs.readFileSync("../crates/qrp-cli/src/fx_orders.rs", "utf8");
const constant = (name: string): string => {
  const m = new RegExp(`const ${name}: &str = "([^"]*)";`).exec(source());
  expect(m, `fx_orders.rs no longer has \`const ${name}: &str = "…";\` where this test reads it`).not.toBeNull();
  return m![1];
};

it("has the sentence of the ledger the Service could not read, word for word, as the screen looks for it", () => {
  expect(constant("PROTECT_UNREAD_WORDS")).toBe(LEDGER_UNREAD_WORDS);
});

it("has the mark the Service puts on that plan as the screen reads it, and the screen's Japanese sentence is the same one", () => {
  expect(constant("LEDGER_UNREAD_WORDS_CODE")).toBe("LEDGER_UNREAD");
  expect((ja as Record<string, string>)["fxo.ledgerUnread"]).toBe(LEDGER_UNREAD_WORDS);
  setLang("en");
  try { expect(wordsOf(constant("PROTECT_UNREAD_WORDS"), constant("LEDGER_UNREAD_WORDS_CODE"))).toMatch(/^The order ledger could not be read/); } finally { setLang("ja"); }
});

// The words of a stop-loss or take-profit not put on, and of the warnings of a close, are said in English by the screen from their `words_code`.
// This reads the codes, the values and the Japanese sentences off the same source and fails when one of them is not as the screen has it.
const SENTENCES: Record<string, { key: string; values: boolean }> = {
  GUARD_AT_BROKER_OF: { key: "fxl.guard.atBroker", values: true },
  GUARD_AT_BROKER_MAYBE: { key: "fxl.guard.maybe", values: true },
  GUARD_UNREAD: { key: "fxl.guard.unread", values: false },
  CLOSE_GUARD_AT_BROKER: { key: "fxl.guard.warnFound", values: true },
  CLOSE_ORDERS_UNREAD: { key: "fxl.guard.warnUnread", values: false },
};

it("has every code of the words of a guard that the Service says, and no code the screen does not know, with the values the screen reads", () => {
  const said = [...source().matchAll(/code: "((?:GUARD_AT_BROKER_OF|GUARD_AT_BROKER_MAYBE|GUARD_UNREAD|CLOSE_[A-Z_]+))"/g)].map(m => m[1]);
  expect([...new Set(said)].sort()).toEqual(Object.keys(SENTENCES).sort());
  expect(Object.keys(GUARD_WORDS).sort()).toEqual(Object.keys(SENTENCES).sort());
  // The count is the one value there is, named `count`, in the codes that carry it.
  for (const [code] of Object.entries(SENTENCES).filter(([, v]) => v.values)) {
    const at = source().indexOf(`code: "${code}"`);
    expect(source().slice(at, at + 120), code).toContain(`values: json!({"count": count})`);
  }
});

it("has the Japanese sentence of each of those codes, word for word, as the screen keeps it (and the English has the same places)", () => {
  // The two sentences that end with the same one put it in by name (`{FORGET_REMEMBERED}`): read with the constant in its place.
  const rs = source().replaceAll("{FORGET_REMEMBERED}", constant("FORGET_REMEMBERED"));
  for (const [code, { key }] of Object.entries(SENTENCES)) {
    const jaText = (ja as Record<string, string>)[key];
    expect(rs, `${code}: the screen's Japanese copy is not in fx_orders.rs`).toContain(`"${jaText}"`);
    setLang("en");
    try {
      const said = guardWords(jaText, code, { count: 7 });
      // (The names of the buttons of the providers screen, which has no English, are quoted as they are on it.)
      expect(said.replace(/“[^”]*”/g, ""), code).not.toMatch(/[ぁ-んァ-ン一-龥]/);
      expect(said.includes("7"), code).toBe(jaText.includes("{count}"));
      expect(guardWords(jaText, code, {}), code).not.toContain("{");
    } finally { setLang("ja"); }
    // Japanese: the Service's words, as said.
    expect(guardWords(jaText, code, { count: 7 })).toBe(jaText);
  }
  // A code the screen does not know is shown as said, in English too.
  setLang("en");
  try { expect(guardWords("別の文", "OTHER_CODE", {})).toBe("別の文"); } finally { setLang("ja"); }
});
