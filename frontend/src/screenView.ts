// What a screen shows now, for the AI beside it (design 2026-12-09-ai-page-aware 2.1): the screen's own figures and rows, cut to fit.

/** The most bytes (as JSON) of a screen's view the AI is given (the limit the Service's screen AI had, removed on 2026-12-19), with room for the rest of the state. */
export const VIEW_BYTES = 15_500;

/** `value` with every list cut to its first `rows` items (and how many there were), strings cut to `chars`, and depth to 6. */
function cut(value: unknown, rows: number, chars: number, depth = 0): unknown {
  if (typeof value === "string") return value.length > chars ? `${value.slice(0, chars)}…` : value;
  if (typeof value === "number") return Number.isFinite(value) ? Math.round(value * 1e6) / 1e6 : null;
  if (value === null || typeof value !== "object") return value;
  if (depth >= 6) return "…";
  if (Array.isArray(value)) {
    const kept = value.slice(0, rows).map(v => cut(v, rows, chars, depth + 1));
    return value.length > rows ? [...kept, `…ほか${value.length - rows}件`] : kept;
  }
  return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, cut(v, rows, chars, depth + 1)]));
}

/**
 * Fits a screen's view into the Service's limit: lists are cut shorter (60, 30, 15, 8, 4 items) until it fits; undefined when even
 * the shortest does not (the screen then tells its kind and path only).
 */
export function fitView(view: Record<string, unknown> | undefined): Record<string, unknown> | undefined {
  if (!view) return undefined;
  for (const [rows, chars] of [[120, 2_000], [60, 1_000], [30, 600], [15, 300], [8, 200], [4, 120]]) {
    const fitted = cut(view, rows, chars) as Record<string, unknown>;
    if (JSON.stringify(fitted).length <= VIEW_BYTES) return fitted;
  }
  return undefined;
}

/** A time of the screen (UTC ms) as the reader sees it: JST, to the minute. */
export function jstMinute(ms: number): string {
  const d = new Date(ms + 9 * 3_600_000);
  return `${d.toISOString().slice(0, 16).replace("T", " ")} JST`;
}

/**
 * The bars a currency chart shows, as mid prices (OHLC) at JST minutes: how many the span holds, and the newest `limit` of them,
 * newest first (so a view cut shorter to fit still keeps the newest), with a note saying so. The AI otherwise read the bars it got as
 * the whole span (12-09: 180 on screen, 120 given, answered as 2 hours).
 */
export function fxBarsView(k: { t: number[]; bid: number[][]; ask: number[][] } | undefined, from: number, to: number, digits: number, limit = 120) {
  const inSpan = k ? k.t.flatMap((t, i) => t >= from && t < to ? [i] : []) : [];
  const at = inSpan.slice(-limit).reverse();
  const mid = (j: number, i: number) => Number(((k!.bid[j][i] + k!.ask[j][i]) / 2).toFixed(digits + 1));
  const bars = at.map(i => ({ t: jstMinute(k!.t[i]), o: mid(0, i), h: mid(1, i), l: mid(2, i), c: mid(3, i) }));
  const note = at.length === 0 ? "範囲の中に足がない"
    : at.length < inSpan.length
      ? `画面の範囲の${inSpan.length}本のうち新しい${at.length}本(${bars.at(-1)!.t}〜${bars[0].t})。新しい順。長さに合わせてさらに減ることがある(末尾の「…ほか」)`
      : `画面の範囲の${inSpan.length}本すべて(${bars.at(-1)!.t}〜${bars[0].t})。新しい順。長さに合わせて減ることがある(末尾の「…ほか」)`;
  return { on_screen: inSpan.length, given: at.length, note, bars };
}
