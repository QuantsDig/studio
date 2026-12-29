import type { ReactNode } from "react";

/**
 * A box around one chart (an svg or canvas drawn as a picture) that has other parts above it in the same place: its title, its period
 * buttons, its legend. The 合成データ mark of the synthetic data (styles.css `.synthetic-data`) is laid at the top left of the box that
 * holds the picture directly, so with only the picture inside, the mark lies on the picture's own corner and not over those parts (旧番号 1848).
 * A chart that is the first thing in its box needs no ChartBox.
 */
export function ChartBox({ children }: { children: ReactNode }) {
  return <div className="chart-box">{children}</div>;
}
