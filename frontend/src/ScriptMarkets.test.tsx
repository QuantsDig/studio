import { useState } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { priceBandProblem, readMarkets, readPriceBand, ScriptMarkets, ScriptPriceBand, writeMarkets, writePriceBand } from "./ScriptMarkets";

const BODY = "\nentry(s.close > 1)\nexit(s.close < 1)";
const plain = `import primary jquants.equity.daily as s${BODY}`;

const IMPORT = "import primary jquants.equity.daily as s";
const withUniverse = (terms: string, comment = "") => `${IMPORT}\nuniverse(${terms})${comment}${BODY}`;

it("reads the markets from the script's universe(…): none written is all three", () => {
  expect(readMarkets(plain)).toEqual([111, 112, 113]);
  expect(readMarkets(withUniverse("market_in(112,111)"))).toEqual([111, 112]);
  expect(readMarkets(withUniverse("market_in( 111 , 113 )", "  # プライムとグロース"))).toEqual([111, 113]);
  expect(readMarkets(withUniverse("sector_in(3050,3100), market_in(113)"))).toEqual([113]);
  // A term it cannot read, or no primary import, is not guessed at.
  expect(readMarkets(withUniverse("market_in(101)"))).toBeNull();
  expect(readMarkets(`import jquants.equity.daily as s${BODY}`)).toBeNull();
  expect(readMarkets("")).toBeNull();
  // A call over several lines, or two calls, are not read.
  expect(readMarkets(`${IMPORT}\nuniverse(\n  market_in(111)\n)${BODY}`)).toBeNull();
  expect(readMarkets(`${IMPORT}\nuniverse(market_in(111))\nuniverse(price_max(500))${BODY}`)).toBeNull();
  // A commented-out line is not the import or the call.
  expect(readMarkets(`# universe(market_in(111))\n${plain}`)).toEqual([111, 112, 113]);
  // Something else after the alias is not read.
  expect(readMarkets(`${IMPORT} extra${BODY}`)).toBeNull();
});

it("rewrites only the universe line: a subset writes the sorted term, all three or none writes none, the other terms and the comment stay", () => {
  expect(writeMarkets(plain, [112, 111])).toBe(withUniverse("market_in(111,112)"));
  expect(writeMarkets(plain, [113])).toBe(withUniverse("market_in(113)"));
  expect(writeMarkets(withUniverse("market_in(111)"), [111, 112, 113])).toBe(plain);
  expect(writeMarkets(withUniverse("market_in(111)"), [])).toBe(plain);
  expect(writeMarkets(withUniverse("sector_in(3050), market_in(111)", "  # 絞り"), [112])).toBe(withUniverse("market_in(112), sector_in(3050)", "  # 絞り"));
  expect(writeMarkets(withUniverse("sector_in(3050), market_in(111)"), [111, 112, 113])).toBe(withUniverse("sector_in(3050)"));
  // The call goes when it is left empty (a comment on its line stays); it is added after the primary import.
  expect(writeMarkets(withUniverse("market_in(111)", "  # 絞り"), [111, 112, 113])).toBe(`${IMPORT}\n# 絞り${BODY}`);
  expect(writeMarkets(`$w:5\n${plain}`, [111])).toBe(`$w:5\n${withUniverse("market_in(111)")}`);
  // Without a primary import there is nothing to rewrite.
  expect(writeMarkets(`import jquants.equity.daily as s${BODY}`, [111])).toBe(`import jquants.equity.daily as s${BODY}`);
});

it("keeps the dynamic terms of the universe (dsl.md §5) when the boxes rewrite it", () => {
  const dynamic = "group_top_n(s.market_cap, g, 50), s.turnover > 1e8";
  expect(readMarkets(withUniverse(`market_in(111), ${dynamic}`))).toEqual([111]);
  expect(readMarkets(withUniverse(dynamic))).toEqual([111, 112, 113]);
  expect(writeMarkets(withUniverse(`market_in(111), ${dynamic}`), [112, 113])).toBe(withUniverse(`market_in(112,113), ${dynamic}`));
  expect(writeMarkets(withUniverse(`market_in(111), ${dynamic}`), [111, 112, 113])).toBe(withUniverse(dynamic));
  expect(writePriceBand(withUniverse(dynamic), "..5000")).toBe(withUniverse(`${dynamic}, price_max(5000)`));
  expect(readPriceBand(withUniverse(`${dynamic}, price_min(500)`))).toBe("500..");
});

it("shows the checkboxes of the script's markets, rewrites the script on a click and keeps the last box checked", () => {
  const change = vi.fn();
  const view = render(<ScriptMarkets script={plain} onChange={change} />);
  expect(screen.getAllByRole("checkbox").map(c => (c as HTMLInputElement).checked)).toEqual([true, true, true]);
  fireEvent.click(screen.getByRole("checkbox", { name: /スタンダード/ }));
  expect(change).toHaveBeenLastCalledWith(withUniverse("market_in(111,113)"));
  view.rerender(<ScriptMarkets script={withUniverse("market_in(111,113)")} onChange={change} />);
  expect(screen.getByRole("checkbox", { name: /スタンダード/ })).not.toBeChecked();
  expect(screen.getByText(/2022-04の再編より前/)).toBeTruthy();
  fireEvent.click(screen.getByRole("checkbox", { name: /スタンダード/ }));
  expect(change).toHaveBeenLastCalledWith(plain);
  view.rerender(<ScriptMarkets script={withUniverse("market_in(113)")} onChange={change} />);
  expect(screen.getByRole("checkbox", { name: /グロース/ })).toBeDisabled();
  view.rerender(<ScriptMarkets script={`import jquants.equity.daily as s${BODY}`} onChange={change} />);
  for (const box of screen.getAllByRole("checkbox")) expect(box).toBeDisabled();
});

it("keeps the price terms (dsl.md §5) when the boxes rewrite the market term", () => {
  const banded = withUniverse("price_min(500), price_max(5000)");
  expect(readMarkets(banded)).toEqual([111, 112, 113]);
  expect(readPriceBand(banded)).toBe("500..5000");
  expect(readPriceBand(plain)).toBeNull();
  expect(readPriceBand(withUniverse("market_in(111), price_min(500), price_max(5000)", "  # 帯"))).toBe("500..5000");
  expect(readPriceBand(withUniverse("price_max(5000), market_in(111)"))).toBe("..5000");
  expect(readPriceBand(withUniverse("price_min(500)"))).toBe("500..");
  expect(writeMarkets(banded, [111, 112])).toBe(withUniverse("market_in(111,112), price_min(500), price_max(5000)"));
  expect(writeMarkets(withUniverse("market_in(111), price_min(500), price_max(5000)", "  # 帯"), [111, 112, 113])).toBe(withUniverse("price_min(500), price_max(5000)", "  # 帯"));
  // An alias spelled like a term is only the alias.
  expect(readPriceBand(`import primary jquants.equity.daily as price_min${BODY}`)).toBeNull();
});

it("writes the price terms after the others, keeps a comment, and removes them for an empty band", () => {
  expect(writePriceBand(plain, "500..5000")).toBe(withUniverse("price_min(500), price_max(5000)"));
  expect(writePriceBand(plain, "..5000")).toBe(withUniverse("price_max(5000)"));
  expect(writePriceBand(withUniverse("market_in(112,111), price_min(500), price_max(5000)", "  # 帯"), "..3000")).toBe(withUniverse("market_in(112,111), price_max(3000)", "  # 帯"));
  expect(writePriceBand(withUniverse("market_in(111), price_min(500)"), null)).toBe(withUniverse("market_in(111)"));
  expect(writePriceBand(withUniverse("price_min(500)"), null)).toBe(plain);
  // Without a primary import it can read, the script is returned as it was.
  expect(writePriceBand(`import jquants.equity.daily as s${BODY}`, "500..5000")).toBe(`import jquants.equity.daily as s${BODY}`);
});

it("names what is wrong with a price band", () => {
  expect(priceBandProblem("", "")).toBeNull();
  expect(priceBandProblem("500", "")).toBeNull();
  expect(priceBandProblem("", "5000")).toBeNull();
  expect(priceBandProblem("500.5", "5000")).toBeNull();
  expect(priceBandProblem("0", "")).toMatch(/下限/);
  expect(priceBandProblem("", "-1")).toMatch(/上限/);
  expect(priceBandProblem("abc", "")).toMatch(/下限/);
  expect(priceBandProblem("500.", "")).toMatch(/下限/);
  expect(priceBandProblem("5000", "500")).toMatch(/下限は上限以下/);
});

it("types a price band into the script, and keeps the script as it was while the band is not valid", () => {
  const written: string[] = [];
  function Harness() {
    const [script, setScript] = useState(plain);
    return <ScriptPriceBand script={script} onChange={s => { written.push(s); setScript(s); }} />;
  }
  render(<Harness />);
  const lo = screen.getByRole("textbox", { name: "価格帯の下限" });
  const hi = screen.getByRole("textbox", { name: "価格帯の上限" });
  fireEvent.change(lo, { target: { value: "500" } });
  expect(written.at(-1)).toBe(withUniverse("price_min(500)"));
  fireEvent.change(hi, { target: { value: "5000" } });
  expect(written.at(-1)).toBe(withUniverse("price_min(500), price_max(5000)"));
  // A band the language refuses is shown with its reason and not written.
  const before = written.length;
  fireEvent.change(hi, { target: { value: "100" } });
  expect(screen.getByRole("alert")).toHaveTextContent("下限は上限以下");
  expect(written).toHaveLength(before);
  expect(hi).toHaveAttribute("aria-invalid", "true");
  // Decimals can be typed (the box does not snap back while the number is unfinished).
  fireEvent.change(hi, { target: { value: "5000.5" } });
  expect(screen.queryByRole("alert")).toBeNull();
  expect(written.at(-1)).toBe(withUniverse("price_min(500), price_max(5000.5)"));
  // Both emptied: no clause.
  fireEvent.change(lo, { target: { value: "" } });
  fireEvent.change(hi, { target: { value: "" } });
  expect(written.at(-1)).toBe(plain);
});

it("shows the band the script has, and cannot be used without a primary import it can read", () => {
  const { rerender } = render(<ScriptPriceBand script={withUniverse("market_in(111), price_min(500), price_max(5000)")} onChange={() => {}} />);
  expect(screen.getByRole("textbox", { name: "価格帯の下限" })).toHaveValue("500");
  expect(screen.getByRole("textbox", { name: "価格帯の上限" })).toHaveValue("5000");
  // The script changes from outside (a version loaded): the boxes follow.
  rerender(<ScriptPriceBand script={withUniverse("price_max(3000)")} onChange={() => {}} />);
  expect(screen.getByRole("textbox", { name: "価格帯の下限" })).toHaveValue("");
  expect(screen.getByRole("textbox", { name: "価格帯の上限" })).toHaveValue("3000");
  rerender(<ScriptPriceBand script={`import jquants.equity.daily as s${BODY}`} onChange={() => {}} />);
  expect(screen.getByRole("textbox", { name: "価格帯の下限" })).toBeDisabled();
  expect(screen.getByText(/ここでは指定できません/)).toBeInTheDocument();
});
