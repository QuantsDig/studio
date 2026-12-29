import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { ESides, netPercent, sidePercent } from "./ESides";

// The two sides of E as qql.md 2.8 has them (synthetic: E of 4, 2, 1.25 above 1; 0.75, 0.5, 0.25, 0 below).
const sides = {
  gains: { instruments: 3, sum: 4.25, top_1_sum: 3, top_5_sum: 4.25, top_10_sum: 4.25, effective: 1.788 },
  losses: { instruments: 4, sum: 2.5, top_1_sum: 1, top_5_sum: 2.5, top_10_sum: 2.5, effective: 3.333 },
  net: 1.75, gain_to_loss: 1.7,
  tails: [
    { times: 1.05, gains: { instruments: 3, sum: 4.25 }, losses: { instruments: 4, sum: 2.5 }, net_instruments: -1, net: 1.75 },
    { times: 3, gains: { instruments: 1, sum: 3 }, losses: { instruments: 2, sum: 1.75 }, net_instruments: -1, net: 1.25 },
  ],
};

it("says both sides with their sizes, and the tails from the outside in", () => {
  render(<ESides sides={sides} />);
  const head = screen.getByRole("region", { name: "勝ち側と負け側" });
  expect(head.textContent).toContain("増えた銘柄 3（増えた分の和 +425%）");
  expect(head.textContent).toContain("減った銘柄 4（減った分の和 −250%）");
  expect(head.textContent).toContain("差 +175%");
  expect(head.textContent).toContain("1.70倍");
  const rows = screen.getByRole("list", { name: "端から内への勝ち側と負け側" }).querySelectorAll("li");
  // ×3 first (outside), its inverse ⅓ on the loss side.
  expect(rows[0].textContent).toContain("×0.33｜×3");
  expect(rows[1].textContent).toContain("×0.95｜×1.05");
  expect(screen.getByRole("img").getAttribute("aria-label")).toContain("−250%");
});

it("writes sums in % of one instrument's money", () => {
  expect(sidePercent(12.3, "+")).toBe("+1,230%");
  expect(sidePercent(0.042, "−")).toBe("−4.2%");
  expect(sidePercent(0, "+")).toBe("0%");
  expect(netPercent(-0.5)).toBe("−50%");
  expect(sidePercent(null)).toBe("—");
});
