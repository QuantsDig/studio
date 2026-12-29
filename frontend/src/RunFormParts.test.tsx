import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { expect, it } from "vitest";
import { MoreConditions, SettingsHint } from "./RunFormParts";

/** A fold with one required field, as the operation's form has. */
function Form() {
  const [value, setValue] = useState("");
  return <MoreConditions summary="条件" now={value} needed={value.trim() === ""}>
    <label>欄<input aria-label="欄" value={value} onChange={e => setValue(e.target.value)} /></label>
  </MoreConditions>;
}

it("stays open once a missing value is typed, so the field typed in is not hidden", () => {
  const { container } = render(<Form />);
  const fold = container.querySelector("details")!;
  expect(fold.open).toBe(true);
  fireEvent.change(screen.getByLabelText("欄"), { target: { value: "3" } });
  expect(fold.open).toBe(true);
  expect(fold.querySelector("summary")!.textContent).toContain("（3）");
});

it("starts closed when nothing is missing", () => {
  const { container } = render(<MoreConditions summary="条件" now="既定" needed={false}><span /></MoreConditions>);
  expect(container.querySelector("details")!.open).toBe(false);
});

it("says where the first value comes from, or that the data settings have none, with the way there", () => {
  const { rerender } = render(<SettingsHint from example="例 1（100株）" />);
  expect(screen.getByText(/初めはデータ設定の値です/)).toBeTruthy();
  rerender(<SettingsHint from={false} example="例 1（100株）" />);
  expect(screen.getByText(/データ設定にまだ値がありません/)).toBeTruthy();
  const setup = screen.getByRole("link", { name: "データ設定（新しいタブ）" });
  expect(setup.getAttribute("href")).toBe("/setup");
  expect(setup.getAttribute("target")).toBe("_blank");
});

/** Opened only because the data settings had not arrived yet, it closes when they do; once typed in, it stays. */
it("closes again when the missing value arrives untyped, and stays open once typed in", () => {
  const fold = (needed: boolean) => <MoreConditions summary="費用" now="既定" needed={needed}><input aria-label="欄" /></MoreConditions>;
  const { rerender } = render(fold(true));
  const details = screen.getByText("費用").closest("details")!;
  expect(details.open).toBe(true);
  rerender(fold(false));
  expect(details.open).toBe(false);
  rerender(fold(true));
  expect(details.open).toBe(true);
  fireEvent.input(screen.getByLabelText("欄"), { target: { value: "1" } });
  rerender(fold(false));
  expect(details.open).toBe(true);
});

it("stays closed until its values are read, so it does not open and close again", () => {
  const fold = (known: boolean, needed: boolean) => <MoreConditions summary="費用" now="既定" needed={needed} known={known}><input aria-label="手数料" /></MoreConditions>;
  const { container, rerender } = render(fold(false, true));
  const details = () => container.querySelector("details")!;
  expect(details().open).toBe(false);
  rerender(fold(true, false));
  expect(details().open).toBe(false);
  rerender(fold(true, true));
  expect(details().open).toBe(true);
});
