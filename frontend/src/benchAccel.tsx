import type { ReactNode } from "react";
import type { BenchState } from "./api";

/**
 * The one place the bench page (Bench.tsx) meets the box of a measure that needs a part this build does not carry. In this build the part is not there:
 * nothing is shown, and the page waits for nothing of it.
 */
export const accelBusy = (_state: BenchState | undefined): boolean => false;
export const accelPolls = (_state: BenchState): boolean => false;

export type AccelPart = {
  /** The line under the title that points to the box (none here). */
  intro: ReactNode;
  /** The box, below the two panes (none here). */
  box: ReactNode;
  /** Something of the box is kept on this machine (nothing here). */
  hasEarlier: boolean;
  /** Forgets what is kept. */
  clear: () => void;
};

export function useAccelPart(_args: { state: BenchState | undefined; busy: boolean; now: number; look: () => void }): AccelPart {
  return { intro: null, box: null, hasEarlier: false, clear: () => {} };
}
