import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import ShapeIcon, { ShapeHelp, levelText, shapeText } from "./ShapeIcon";
import type { PracticeShape } from "./api";

const shape: PracticeShape = {
  stop_width: 0.073,
  d: [0, 0, 1], f: [0, 1, 2], m: [-1, 3, 3],
  returns: { d: [0, 0, 0.01], f: [0, 0.02, 0.05], m: [-0.03, 0.2, 0.2] },
};

describe("ShapeIcon", () => {
  it("names the levels with their sign, long bars first", () => {
    expect([3, 1, 0, -2].map(levelText)).toEqual(["+3", "+1", "0", "−2"]);
    expect(shapeText(shape)).toBe("値動きの形（古い順）: 20日足 −1 +3 +3、5日足 0 +1 +2、日足 0 0 +1。ストップ幅 7.3%");
  });

  it("draws three bars in each of three boxes, a fall hollow and a rise filled", () => {
    const { container } = render(<ShapeIcon shape={shape} />);
    expect(screen.getByRole("img", { name: /20日足 −1 \+3 \+3/ })).toBeTruthy();
    expect(container.querySelectorAll("rect.practice-shape-box")).toHaveLength(3);
    expect(container.querySelectorAll("rect.practice-shape-rise")).toHaveLength(8);
    expect(container.querySelectorAll("rect.practice-shape-fall")).toHaveLength(1);
    // The level 3 bar is three steps tall; a flat tick is thinner than a level 1 bar.
    const heights = [...container.querySelectorAll("rect.practice-shape-rise")].map(r => Number(r.getAttribute("height")));
    expect(Math.max(...heights)).toBe(15);
    expect(Math.min(...heights)).toBeLessThan(5);
  });

  it("says unknown without a shape", () => {
    render(<ShapeIcon shape={null} />);
    expect(screen.getByRole("img", { name: /不明/ })).toBeTruthy();
  });

  it("explains the rounding", () => {
    render(<ShapeHelp />);
    expect(screen.getByText("値動きの形の見方")).toBeTruthy();
  });
});
