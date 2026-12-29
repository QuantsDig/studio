import type { EquityPoint, FillRow } from "./api";
import { t } from "./i18n";
import { num } from "./i18n/fmt";
import type { StepFlag } from "./StrategyChart";

const dayOf = (time: string) => time.slice(0, 10);
/** The tooltip of a sale mark: the day, what the sale settled (signed), and whether it won (the amount is after commission and tax). */
const soldLabel = (day: string, settled: number) => {
  const sign = settled > 0 ? "+" : settled < 0 ? "-" : "";
  return t("curve.sold", { day, amount: `${sign}${t("fmt.yen", { n: num(Math.abs(Math.round(settled))) })}`, result: settled > 0 ? t("curve.won") : t("curve.lost") });
};

/** The staircase of what the sales have settled: the cash plus the open positions at the price they were bought at. */
export type SettledCurve = { points: { day: string; value: number }[]; flags: StepFlag[] };

/**
 * The asset curve with every open position held at its cost (strategy.md §1). The engine gives the line itself (`book` on each
 * point of the curve: cash plus the cost of the holdings, which it keeps through splits and consolidations); the fills only
 * say on which days a sale happened, for the win/loss marks. A result without `book` (an older engine) is rebuilt from the
 * fills, as below.
 *
 * The rebuild: the asset curve with every open position held at its cost: the cash of each valuation day plus the cost
 * of what is still held (the average of its buys), so the line stays flat while a position is open and steps on the day of
 * a sale to what the sale settled (the proceeds less the cost, the commission and the tax). The cash is the engine's; only
 * the cost of the holdings comes from the fills, so the fills must account for the engine's cash: when they do not (a fill
 * missing, or a cash the fills do not explain by more than a rounding) nothing is drawn rather than a made-up line.
 *
 * A consolidation (or a split) changes the shares held with no fill, so the cost book built from the fills alone can keep
 * shares the engine no longer has (5 shares consolidated into 1, then the 1 sold: the book thinks 4 are left and keeps their
 * cost for ever, and calls the sale a partial one). The book is checked against the engine's count of positions at the end
 * (`openPositions`): when they differ, nothing is drawn. This catches the wrong book, not every wrong book (a phantom and a
 * missing position that cancel in the count are not caught); the exact line needs the engine's cost book per valuation day.
 */
export function settledCurve(curve: EquityPoint[], fills: FillRow[], initialCash: number, finalCash: number, openPositions: number): SettledCurve | undefined {
  if (curve.length === 0) return undefined;
  if (curve.every(p => typeof p.book === "number")) return bookCurve(curve, fills, initialCash);
  const ordered = fills.map((f, i) => ({ f, i })).sort((a, b) => a.f.fill_time.localeCompare(b.f.fill_time) || a.i - b.i).map(x => x.f);
  const explained = ordered.reduce((cash, f) => cash - f.quantity * f.price - f.cost, initialCash);
  // Cash handed back in place of a fraction of a share, and the rounding, are small; a missing fill is not.
  if (Math.abs(explained - finalCash) > Math.max(100, Math.abs(initialCash) * 0.001)) return undefined;

  const held = new Map<string, { quantity: number; cost: number }>();
  const points: SettledCurve["points"] = [];
  const flags: StepFlag[] = [];
  let next = 0;
  for (const point of curve) {
    const day = dayOf(point.as_of);
    let settled = 0;
    let sold = false;
    while (next < ordered.length && dayOf(ordered[next].fill_time) <= day) {
      const f = ordered[next++];
      const position = held.get(f.instrument_id) ?? { quantity: 0, cost: 0 };
      if (f.quantity > 0) {
        position.quantity += f.quantity;
        position.cost += f.quantity * f.price;
      } else {
        const out = -f.quantity;
        // A split makes the shares sold more than the shares bought: the whole cost leaves with them.
        const share = position.quantity > 0 ? Math.min(1, out / position.quantity) : 0;
        const basis = position.cost * share;
        settled += out * f.price - basis - f.cost;
        position.quantity = Math.max(0, position.quantity - out);
        position.cost -= basis;
        sold = true;
      }
      held.set(f.instrument_id, position);
    }
    let book = 0;
    for (const p of held.values()) book += p.cost;
    points.push({ day, value: point.cash + book });
    // A sale that settled exactly nothing is neither a win nor a loss: it has no mark.
    if (sold && settled !== 0) flags.push({ day, up: settled > 0, label: soldLabel(day, settled) });
  }
  let stillHeld = 0;
  for (const p of held.values()) if (p.quantity > 0) stillHeld++;
  if (stillHeld !== openPositions) return undefined;
  return { points, flags };
}

/** The engine's line (`book`), stepping on the day of a sale by what the sale settled: the book moves only with a sale (a buy adds its cost and commission to both the cost and the cash). */
function bookCurve(curve: EquityPoint[], fills: FillRow[], initialCash: number): SettledCurve {
  const saleDays = new Set(fills.filter(f => f.quantity < 0).map(f => dayOf(f.fill_time)));
  const days = curve.map(p => dayOf(p.as_of));
  const sold = new Set<number>();
  // A sale belongs to the first valuation on or after its day (the same rule as the engine's ledger).
  let at = 0;
  for (const sale of [...saleDays].sort()) {
    while (at < days.length && days[at] < sale) at++;
    if (at < days.length) sold.add(at);
  }
  const points = curve.map((p, i) => ({ day: days[i], value: p.book! }));
  const flags: StepFlag[] = [];
  for (const i of [...sold].sort((a, b) => a - b)) {
    const settled = points[i].value - (i > 0 ? points[i - 1].value : initialCash);
    const day = days[i];
    if (Math.abs(settled) >= 0.5) flags.push({ day, up: settled > 0, label: soldLabel(day, settled) });
  }
  return { points, flags };
}
