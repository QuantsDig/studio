/**
 * The example of the made-up pair (DemoTry.tsx `/try`, and the public demo's new Strategy): a moving-average cross on DIG/JPY's
 * 15-minute bars. Apart from the page so that the Strategy editor takes it without the charts.
 */

/** The asset of the made-up pair (qql.md, `synth.fx.xtsjpy.m1`). */
export const MADE_UP_ASSET = "synth.fx.xtsjpy.m1";
/** The frame the example trades and the chart draws. */
export const DEMO_FRAME = "m15" as const;

export type Setting = { short: number; long: number };
export const DEFAULTS: [Setting, Setting] = [{ short: 20, long: 75 }, { short: 5, long: 25 }];

/**
 * The example script for one setting: a buy where the short average crosses above the long one, closed where it crosses below
 * (strategy.md 2.2b). Buys only (2026-12-20): with a sale from the cross below beside it, the buy never came, since the cross up closes
 * the sale on that bar and no position is taken on the bar one is closed on, so every trade was a sale. The numbers are written into it; the script is tried as written and never saved.
 */
export function exampleScript({ short, long }: Setting): string {
  return `market(fx, asset = ${MADE_UP_ASSET}, frame = ${DEMO_FRAME})

@comment "短い移動平均の本数（15分足）"
$short_bars:${short}
@comment "長い移動平均の本数（15分足）"
$long_bars:${long}

@comment "短い移動平均"
fast = rolling_mean(m.close, $short_bars)
@comment "長い移動平均"
slow = rolling_mean(m.close, $long_bars)

entry(fast > slow & lag(fast, 1) <= lag(slow, 1))
exit(fast < slow)
`;
}
