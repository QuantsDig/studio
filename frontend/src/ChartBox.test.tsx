import { render } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { ChartBox } from "./ChartBox";
import { VaryHistory } from "./FxVaryCharts";

it("keeps only the picture in the box that holds it, so the synthetic mark lies on the picture and not on the title above (旧番号 1848)", () => {
  const runs = Array.from({ length: 6 }, (_, seq) => ({ seq, values: [seq], numbers: { sum_pips: seq % 2 ? seq * 3 : -seq } }));
  const { container } = render(<div className="synthetic-data"><VaryHistory data={{ names: ["fast_n"], metrics: ["sum_pips"], runs }} metric="sum_pips" setPicked={vi.fn()} /></div>);
  const svg = container.querySelector('svg[role="img"]') as SVGElement;
  expect(svg.parentElement).toHaveClass("chart-box");
  // The title and the note are outside the box, so the mark (the box's top left) cannot lie on them.
  expect(svg.parentElement?.children).toHaveLength(1);
  expect(container.querySelector("h4")?.parentElement).not.toBe(svg.parentElement);
});

it("marks the charts whose y-axis numbers start at the top left, so the synthetic word goes to the top right and not over a number (旧番号 1849)", () => {
  const runs = Array.from({ length: 6 }, (_, seq) => ({ seq, values: [seq], numbers: { sum_pips: seq % 2 ? seq * 3 : -seq } }));
  const { container } = render(<VaryHistory data={{ names: ["fast_n"], metrics: ["sum_pips"], runs }} metric="sum_pips" setPicked={vi.fn()} />);
  expect(container.querySelector('svg[role="img"]')).toHaveAttribute("data-synthetic-mark", "right");
});

it("is a plain box around what it is given", () => {
  const { container } = render(<ChartBox><svg role="img" aria-label="x" /></ChartBox>);
  expect(container.firstElementChild).toHaveClass("chart-box");
  expect(container.firstElementChild?.firstElementChild?.tagName.toLowerCase()).toBe("svg");
});
