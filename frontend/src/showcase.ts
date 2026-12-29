import { createContext, useContext } from "react";

/**
 * Whether the data is the synthetic data made for pictures (the data root holds `SHOWCASE`; `GET /api/setup` says
 * `showcase: true`, docs/spec/runtime.md §1.6.1). Its screens must not pass for real data: they say so in one line and do not
 * name the real sources (J-Quants, 日本銀行, GMOコイン), whose data this is not.
 */
export const ShowcaseContext = createContext(false);
export const useShowcase = () => useContext(ShowcaseContext);
/**
 * Whether the screens read the synthetic data of the install (the demo, runtime.md §1.6), not the pictures' data: its charts carry
 * the watermark 「合成」 (styles.css `.synthetic-data`), and what would act on a market (an order) says it cannot, so an invented price
 * is never taken for a real one (design 2026-12-16-bench-synth-fx §9.3).
 */
export const SyntheticContext = createContext(false);
export const useSynthetic = () => useContext(SyntheticContext);
/** The source a screen names, or 「合成データ」 for the pictures' data. */
export const sourceName = (showcase: boolean, name: string) => showcase ? "合成データ" : name;
