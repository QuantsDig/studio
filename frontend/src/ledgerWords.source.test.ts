import { expect, it } from "vitest";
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
