/**
 * Which data the trial results of the Strategy screen belong to (StrategyPreview.tsx keeps them in memory): the synthetic demo's are
 * not mixed with the real ones, so a switch forgets them. Its own module so that the shell (App.tsx) says the switch without loading
 * the Strategy screen, which is loaded when it is opened.
 */
let scope = false;
let switches = 0;

export function setHistoryScope(demo: boolean) {
  if (demo !== scope) {
    scope = demo;
    switches += 1;
  }
}

/** Counted up at each switch: results kept at another count belong to the other data. */
export function historyScopeSwitches(): number {
  return switches;
}
