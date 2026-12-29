import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import FxKeepOverview from "./FxKeep";

it("says the live bars are made of every pair by themselves, and that only the official bars back the results", () => {
  render(<FxKeepOverview />);
  const box = screen.getByRole("region", { name: "リアルタイムの足" });
  expect(box.textContent).toContain("全14ペア・自動（対象ペア以外も）");
  expect(box.textContent).toContain("試算と成績のもとになるのは、上の「為替の対象ペア」で取り込む公式の1分足だけです");
});
