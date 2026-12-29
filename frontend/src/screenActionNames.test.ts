import { expect, it } from "vitest";
import table from "./screenActions.json";
import { SCREEN_ACTION_NAMES } from "./screenActionNames";

// The screen's sources (tests left out), as text: where each action is declared.
const sources = Object.entries(import.meta.glob(["./**/*.ts", "./**/*.tsx", "!./**/*.test.ts", "!./**/*.test.tsx"], { query: "?raw", import: "default", eager: true }) as Record<string, string>);

it("names the actions of the table the Service is tested against, in its order", () => {
  expect([...SCREEN_ACTION_NAMES]).toEqual(table);
});

it("declares every action of the table on some screen (run_trial in screenBridge.ts, for every screen with a trial)", () => {
  const declaredIn = (name: string) => sources.filter(([, text]) => new RegExp(`name: "${name}"`).test(text)).map(([file]) => file);
  for (const name of table) expect(declaredIn(name), name).not.toEqual([]);
  expect(declaredIn("run_trial")).toContain("./screenBridge.ts");
});
