import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { ApiError } from "./api";
import { LedgerBand, damagedOf, ledgerFactsOf, refusalText, type LedgerFact } from "./FxLedger";
import { setLang } from "./i18n";

afterEach(() => { cleanup(); setLang("ja"); });

const JAPANESE = /[\u3040-\u30fa\u30fc-\u30ff\u3400-\u9fff]/;
const T0 = Date.UTC(2027, 0, 1, 3, 0);
const fact = (over: Partial<LedgerFact> = {}): LedgerFact => ({ account: "a1", name: "GMO", kind: "manual", state: "UNREADABLE", since: T0, checkedAt: T0 + 60_000, months: [], ...over });
const refusal = (values: unknown, code = "LEDGER_DAMAGED") => new ApiError(503, "代わりの文", "FX_LEDGER_UNREADABLE", { error: { code: "FX_LEDGER_UNREADABLE", message: "代わりの文", words_code: code, words_values: values } });

it("reads the damaged line an answer names: the file, and the line when it is a whole number from 1 (else null); no file named is none", () => {
  expect(damagedOf({ month: "2027-01.ndjson", line: 3 })).toEqual({ month: "2027-01.ndjson", line: 3 });
  expect(damagedOf({ month: "2027-01.ndjson", line: null })).toEqual({ month: "2027-01.ndjson", line: null });
  expect([0, -1, 1.5, "3", undefined].map(line => damagedOf({ month: "m", line })?.line)).toEqual([null, null, null, null, null]);
  expect([undefined, null, {}, { month: "" }, { month: 3 }, "x"].map(damagedOf)).toEqual([undefined, undefined, undefined, undefined, undefined, undefined]);
});

it("takes `damaged` of an UNREADABLE ledger into its fact, and of no other state", () => {
  const d = { month: "2027-01.ndjson", line: 3 };
  expect(ledgerFactsOf("GMO", { account: "a1", ledgers: { manual: { state: "UNREADABLE", since: T0, damaged: d }, auto: { state: "UNREADABLE", since: null } } }, 5))
    .toEqual([
      { account: "a1", name: "GMO", kind: "manual", state: "UNREADABLE", since: T0, checkedAt: 5, months: [], damaged: d },
      { account: "a1", name: "GMO", kind: "auto", state: "UNREADABLE", since: null, checkedAt: 5, months: [] },
    ]);
  expect(ledgerFactsOf("GMO", { account: "a1", ledgers: { manual: { state: "MISSING", since: T0, damaged: d } } }, 5)[0].damaged).toBeUndefined();
  // A `damaged` that names no file is the waiting ledger as before.
  expect(ledgerFactsOf("GMO", { account: "a1", ledgers: { manual: { state: "UNREADABLE", damaged: {} } } }, 5)[0].damaged).toBeUndefined();
});

it("says a damaged line in the band (file, line, that waiting does not mend it, what to do), as an alert, in Japanese and in English", () => {
  const f = fact({ damaged: { month: "2027-01.ndjson", line: 3 } });
  const ja = render(<LedgerBand facts={[f]} refresh={() => {}} />);
  const band = screen.getByRole("alert");
  expect(band.textContent).toContain("GMOの手動の注文の記録のファイル 2027-01.ndjson の 3 行目が壊れています。待っても直りません。");
  expect(band.textContent).toContain("待っても直りません。壊れているファイルは、データの場所の下の fx/manual/ にある、その口座のフォルダの中にあります。新しい注文も、決済も、送った注文の見回りも止めています。");
  expect(band.textContent).not.toContain("fx/auto/");
  expect(band.textContent).toContain("取引先の画面で建玉と注文を確かめてから、その月のファイルを別の場所へ移し、記録を作り直してください");
  expect(band.textContent).toContain("作り直すと、その月の注文は QuantsDig の管理から外れ、全自動が新しく注文を出すことがあります");
  expect(band.textContent).not.toContain("読めるようになるまで待ちます");
  // Nothing to press here: the ledger is made again by the way of a ledger that cannot be found, once the file is moved.
  expect(screen.queryByRole("button")).toBeNull();
  ja.unmount();
  setLang("en");
  render(<LedgerBand facts={[f]} refresh={() => {}} />);
  const en = screen.getByRole("alert").textContent!;
  expect(en).toContain("Line 3 of the file 2027-01.ndjson of the ledger of");
  expect(en).toContain("Waiting will not mend it. The file is in that account's folder under fx/manual/ in the data location. New orders, closes and the checks of sent orders are paused.");
  expect(en).toContain("move that month's file to another place and make the ledger again");
  expect(en).toContain("automatic trading may send new orders");
  expect(en.replace(/GMO/g, "")).not.toMatch(JAPANESE);
});

it("names fx/auto/ for the ledger of automatic orders, and never a number of an account or a path", () => {
  render(<LedgerBand facts={[fact({ kind: "auto", account: "acct-123", damaged: { month: "2027-01.ndjson", line: 3 } })]} refresh={() => {}} />);
  const text = screen.getByRole("alert").textContent!;
  expect(text).toContain("データの場所の下の fx/auto/ にある、その口座のフォルダの中にあります");
  expect(text).not.toContain("fx/manual/");
  expect(text).not.toContain("acct-123");
});

it("says a damaged line whose line cannot be told as such, and keeps the waiting band for an UNREADABLE ledger without a damaged line", () => {
  render(<LedgerBand facts={[fact({ damaged: { month: "2027-01.ndjson", line: null } })]} refresh={() => {}} />);
  expect(screen.getByRole("alert").textContent).toContain("記録のファイル 2027-01.ndjson に、壊れた行があります(行は特定できません)。待っても直りません。");
  cleanup();
  render(<LedgerBand facts={[fact()]} refresh={() => {}} />);
  expect(screen.getByRole("status").textContent).toContain("いま読めません");
  expect(screen.getByRole("status").textContent).toContain("読めるようになるまで待ちます");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("says the refusal of a press with LEDGER_DAMAGED with the file and the line, and any other code or no file as the waiting sentence", () => {
  expect(refusalText(refusal({ month: "2027-01.ndjson", line: 3 }))).toMatch(/^為替の注文の記録のファイル 2027-01.ndjson の 3 行目が壊れています。待っても直りません。壊れているファイルは、データの場所の下の fx\/manual\/\(手動\)か fx\/auto\/\(全自動\)にある、その口座のフォルダの中にあります。新しい注文も、決済も、送った注文の見回りも止めています。/);
  expect(refusalText(refusal({ month: "2027-01.ndjson", line: null }))).toContain("に、壊れた行があります(行は特定できません)");
  expect(refusalText(refusal({ month: "2027-01.ndjson", line: 3 }, "SOMETHING_NEW"))).toMatch(/^為替の注文の記録を、いま読めません。/);
  expect(refusalText(refusal({ line: 3 }))).toMatch(/^為替の注文の記録を、いま読めません。/);
  expect(refusalText(new ApiError(503, "x", "FX_LEDGER_UNREADABLE"))).toMatch(/^為替の注文の記録を、いま読めません。/);
  setLang("en");
  const said = refusalText(refusal({ month: "2027-01.ndjson", line: 3 }));
  expect(said).toMatch(/^Line 3 of the file 2027-01.ndjson of the order ledger is damaged. Waiting will not mend it. The file is in that account's folder under fx\/manual\/ \(manual\) or fx\/auto\/ \(automatic\) in the data location. New orders, closes/);
  expect(said).not.toMatch(JAPANESE);
  expect(refusalText(refusal({ month: "2027-01.ndjson", line: null }))).toContain("has a damaged line (which line cannot be told)");
});
