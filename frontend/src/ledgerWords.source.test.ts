import { expect, it } from "vitest";
import { BEHIND_WORDS, GUARD_WORDS, damagedText, guardWords, refusalText } from "./FxLedger";
import { ApiError } from "./api";
import { LEDGER_UNREAD_WORDS, OLD_REMAINS_WORDS, STOP_NOT_KNOWN_WORDS, wordsOf } from "./FxOrderTicket";
import { setLang } from "./i18n";
import { en } from "./i18n/en";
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

// The sentences a function of fx_orders.rs makes, in the order written.
const sentencesOf = (name: string) => [...(new RegExp(`fn ${name}\\([\\s\\S]*?\\n}\\n`).exec(source())?.[0] ?? "").matchAll(/format!\(\s*"([^"]*)"/g)].map(m => m[1]);

it("has the words by which the screen knows that the stop-loss taken off seems to be still at the broker, in the one of the sentences of a close done in part that says so", () => {
  const [, rests, bare] = sentencesOf("part_closed_words");
  expect(rests).toContain(OLD_REMAINS_WORDS);
  expect(bare).toBeTruthy();
  expect(bare).not.toContain(OLD_REMAINS_WORDS);
});

it("has the words by which the screen tells the three sentences of a position that holds another quantity than planned apart: each of the two in its own sentence alone", () => {
  const all = sentencesOf("size_changed_words");
  expect(all).toHaveLength(3);
  expect(all.map(s => [s.includes(OLD_REMAINS_WORDS), s.includes(STOP_NOT_KNOWN_WORDS), s.includes("建玉に損切りが付いていません")]).sort()).toEqual([[false, false, true], [false, true, false], [true, false, false]]);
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

// The words of a new order that was not sent because the ledgers and the broker were not compared (R67), and the mark that says which (fx_orders_behind.rs).
const behind = () => fs.readFileSync("../crates/qrp-cli/src/fx_orders_behind.rs", "utf8");
const behindSentence = (): string => {
  const m = /format!\(\s*"([^"]*説明できない物があるため[^"]*)"/.exec(behind());
  expect(m, "fx_orders_behind.rs no longer has the format!(\"…\") sentence of LEDGER_BEHIND where this test reads it").not.toBeNull();
  return m![1];
};

it("has the codes of the words of a new order not sent for the check of the ledgers as the Service says them, with the values the screen reads", () => {
  const said = [...behind().matchAll(/\("(LEDGER_[A-Z_]+)", (?:message|UNREAD_MESSAGE)/g)].map(m => m[1]);
  expect([...new Set(said)].sort()).toEqual(Object.keys(BEHIND_WORDS).sort());
  // The counts of LEDGER_BEHIND, named as the screen reads them; LEDGER_CHECK_UNREAD has none.
  expect(behind()).toContain('json!({"positions": p, "orders": o, "executions": e})');
  expect(behind()).toContain('json!({"words_code": code, "words_values": values})');
  // The reasons of the steps, and the answers of the button 「確かめた」 (the screen reads the counts and ids beside the error).
  for (const word of ["NOT_SENT_LEDGER_BEHIND", "NOT_SENT_LEDGER_CHECK_UNREAD", '"code": "FX_LEDGER_BROKER_HOLDS"', '"ids": {"positions"', '"complete"', '"lasts_until": "SERVICE_STOPPED"', "accept_open", "human_confirmed"]) expect(behind(), word).toContain(word);
});

it("has the Japanese sentences of those codes, word for word, as the screen keeps them (counts named as the screen names them), and the English has the same places", () => {
  const rs = behind();
  const theJa = (key: string) => (ja as Record<string, string>)[key];
  const unread = /const UNREAD_MESSAGE: &str = "([^"]*)";/.exec(rs)![1];
  expect(theJa("fxl.behind.unread")).toBe(unread);
  expect(theJa("fxl.behind.words").replaceAll("{positions}", "{p}").replaceAll("{orders}", "{o}").replaceAll("{executions}", "{e}")).toBe(behindSentence());
  // The sentence tells the person to press the button by its name on the screen.
  expect(theJa("fxl.behind.words")).toContain(`「${theJa("fxl.checked.go")}」`);
  const values = { positions: 3, orders: 2, executions: 7 };
  setLang("en");
  try {
    const words = guardWords(theJa("fxl.behind.words"), "LEDGER_BEHIND", values);
    expect(words.replace(/“[^”]*”/g, "")).not.toMatch(/[ぁ-んァ-ン一-龥]/);
    expect(words).toContain("3 position(s), 2 unfilled new order(s), 7 fill(s)");
    expect(words).toContain(`“${(en as Record<string, string>)["fxl.checked.go"]}”`);
    expect(guardWords(theJa("fxl.behind.words"), "LEDGER_BEHIND", {})).not.toContain("{");
    expect(guardWords(unread, "LEDGER_CHECK_UNREAD", {})).not.toMatch(/[ぁ-んァ-ン一-龥]/);
  } finally { setLang("ja"); }
  // Japanese: the Service's words, as said.
  expect(guardWords(theJa("fxl.behind.words"), "LEDGER_BEHIND", values)).toBe(theJa("fxl.behind.words"));
});

// What is stopped while a ledger cannot be read, cannot be found or has a damaged line is said the same by the Service (the mail and LINE, the refusal) and the screen (the band, the refusal):
// new orders, closes and the checks of sent orders. Each ledger's own: a manual ledger stops the manual ones and an automatic ledger the automatic ones, so no sentence says "automatic" for both.
it("says what is stopped while the ledger cannot be read in the words of the Service's mail, refusal and the screen's band", () => {
  const clause = "新しい注文も、決済も、送った注文の見回りも止めて";
  const auto = fs.readFileSync("../crates/qrp-cli/src/fx_auto.rs", "utf8"), orders = source();
  // The mail and LINE: each of the three has it, once, and no other sentence of the file does.
  const texts = ["LEDGER_UNREAD_TEXT", "LEDGER_MISSING_TEXT", "LEDGER_DAMAGED_TEXT"];
  for (const name of texts) {
    const text = new RegExp(`const ${name}: &str = "([^"]*)";`).exec(auto)?.[1];
    expect(text, `fx_auto.rs no longer has \`const ${name}: &str = "…";\` where this test reads it`).toBeDefined();
    expect(text!.split(clause).length - 1, name).toBe(1);
  }
  expect(auto.split(clause).length - 1, texts.join(", ")).toBe(texts.length);
  // The refusals: the ledger not found, and the one with a damaged line (its message, beside the code the screen reads).
  const missing = /"FX_LEDGER_MISSING",\s*"([^"]*)"/.exec(orders)?.[1], damaged = /"message": format!\("([^"]*)"\),\s*"words_code": "LEDGER_DAMAGED"/.exec(orders)?.[1];
  expect(missing, "the message of FX_LEDGER_MISSING").toContain(clause);
  expect(damaged, "the message of FX_LEDGER_UNREADABLE with LEDGER_DAMAGED").toContain(clause);
  expect(orders.split(clause).length - 1, "FX_LEDGER_MISSING and LEDGER_DAMAGED").toBe(2);
  expect(auto + orders).not.toContain("決済や送った注文の見回り");
  const words = ja as Record<string, string>;
  for (const key of ["fxl.band.missing", "fxl.band.unreadable", "fxl.refused.missing", "fxl.refused.unreadable"]) {
    expect(words[key], key).toContain(clause);
    expect((en as Record<string, string>)[key], key).toContain("New orders, closes and the checks of sent orders are paused");
  }
  // The damaged line, as the screen puts it together: the band (manual and automatic) and the refusal of a press, the line told or not.
  const said = (line: number | null) => [
    ...(["manual", "auto"] as const).map(ledger => damagedText({ month: "2027-01.ndjson", line }, { account: "a", kind: "k", ledger })),
    refusalText(new ApiError(503, "", "FX_LEDGER_UNREADABLE", { error: { words_code: "LEDGER_DAMAGED", words_values: { month: "2027-01.ndjson", line } } })),
  ];
  for (const [lang, words] of [["ja", clause], ["en", "New orders, closes and the checks of sent orders are paused"]] as const) {
    setLang(lang);
    try { for (const text of [...said(3), ...said(null)]) { expect(text).toContain("2027-01.ndjson"); expect(text).toContain(words); } } finally { setLang("ja"); }
  }
});
