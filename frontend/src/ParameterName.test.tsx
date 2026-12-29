import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { ParameterName, ParameterValues } from "./ParameterName";

it("puts the parameter's comment first on one line, with the $name and kind small beside it", () => {
  const { container, rerender } = render(<ParameterName p={{ name: "n", kind: "Int", default: 20, comment: "何日の平均で見るか" }} />);
  expect(screen.getByText("何日の平均で見るか")).toHaveAttribute("title", "$n（整数）");
  expect(container.querySelector("small")).toHaveTextContent("$n（整数）");
  rerender(<ParameterName p={{ name: "n", kind: "Int", default: 20 }} />);
  // Without a comment: the bare name, and how to give it one.
  expect(container).toHaveTextContent("$n（整数） 説明なし（@comment で書けます）");
  expect(container.querySelector("small")).toHaveAttribute("title", "スクリプトの $n の行の直前に @comment \"…\" を書くと、ここに説明が出ます");
});

it("names a value by its comment, and keeps $name=value for one without a comment or an older script's", () => {
  const { container } = render(<ParameterValues separator="、" values={{ n: 20, old: 3, k: "true" }}
    parameters={[{ name: "n", kind: "Int", default: 20, comment: "何日の平均で見るか" }, { name: "k", kind: "Bool", default: true }]} />);
  expect(container).toHaveTextContent("何日の平均で見るか=20、$old=3、$k=true");
  expect(screen.getByText("何日の平均で見るか=20")).toHaveAttribute("title", "$n");
});

it("says the range a search varies a number over, when the script writes its @range", () => {
  const { container } = render(<ParameterName p={{ name: "n", kind: "Int", default: 20, comment: "何日の平均で見るか", range: { from: 5, to: 50 } }} />);
  expect(container).toHaveTextContent("何日の平均で見るか $n（整数） 探す範囲 5〜50");
});
