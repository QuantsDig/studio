// The names of the actions the AI may ask the open screen for (runtime.md 1.4 段2). The table is frontend/src/screenActions.json
// (the Service no longer holds one: its screen AI was removed on 2026-12-19); this copy is what the type checker reads (a JSON import
// gives `string[]`, not the names), and screenActionNames.test.ts holds it equal to the table. A new action: one line in each.
export const SCREEN_ACTION_NAMES = ["overlay_trial", "run_trial", "set_frame", "set_range"] as const;
export type ScreenActionName = (typeof SCREEN_ACTION_NAMES)[number];
