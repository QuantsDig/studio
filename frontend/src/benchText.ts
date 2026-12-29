/**
 * A rate of bars a second as people read it: 万 below 1億, else 億 with two decimals (the user 2026-12-19
 * 「150.12 百万本×通り/秒はちょっと認知負荷高いかも」). Only the words change: the number sent and compared stays bars_per_second.
 */
export const rateText = (perSecond: number) =>
  perSecond >= 1e8 ? `${(perSecond / 1e8).toFixed(2)}億` : `${Math.round(perSecond / 1e4).toLocaleString()}万`;
