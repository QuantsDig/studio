import type { StrategyDefinition, StrategyVersion } from "./api";

/** The definition a saved version runs. Its own module so that the operations and practices screens do not load the Strategy screen for it. */
export function definitionOf(v: StrategyVersion): StrategyDefinition {
  return { script: v.script };
}
