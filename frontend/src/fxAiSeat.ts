// Which accounts an AI in the browser may send currency orders for, while the currency chart is open (旧番号 1475): the chart puts them
// here (the accounts the person let AIs send for, on the accounts screen), and webMcp.ts offers the order tools while there are any.
// Nothing here sends: it only says where the tools may be offered.

/** The accounts the person let AIs send for (`ai_trading`), and what to read again after a tool sent something. */
export type FxAiSeat = { accounts: { id: string; name: string }[]; refresh: () => void };

let seat: FxAiSeat | undefined;
const watchers = new Set<() => void>();

/** Offers the order tools for these accounts (none, or `undefined`: takes them away). Answers how to take back this offer only (a later one stays). */
export function offerFxTrading(s: FxAiSeat | undefined): () => void {
  const next = s && s.accounts.length > 0 ? s : undefined;
  if (next !== seat) { seat = next; for (const w of [...watchers]) w(); }
  return () => { if (next && seat === next) offerFxTrading(undefined); };
}
/** The accounts offered now, if any. */
export const fxSeat = (): FxAiSeat | undefined => seat;
/** Calls `w` now and at each change of the accounts offered; answers how to stop. */
export function watchFxTrading(w: () => void): () => void {
  watchers.add(w); w();
  return () => { watchers.delete(w); };
}
