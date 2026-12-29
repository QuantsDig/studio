import type { Dispatch, SetStateAction } from "react";

/**
 * The period of the edit screen's 確認 (銘柄別の確認) and 試算 (Preview): one period for both, so a
 * period changed in one is the period of the other (ユーザー指示 2026-11-13, 画面の流れ整理).
 * Empty days mean "not set yet": the Preview fills them (直近1年, or the latest result's).
 */
export type Period = { from: string; to: string };

/** The screen holds the period; `StrategyPreview` and `InstrumentTrace` read and change it. */
export type PeriodControl = { period: Period; setPeriod: Dispatch<SetStateAction<Period>> };
