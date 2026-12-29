import { expect, it } from "vitest";
import { SAMPLE_STRATEGY } from "./sampleStrategy";

it("keeps the bundled sample the same as the saved sample file", async () => {
  // The frontend has no Node typings (it is a browser build); the test itself runs in Node, from `frontend/`.
  // @ts-expect-error node:fs has no types here
  const { readFileSync } = await import("node:fs");
  const file = JSON.parse(readFileSync("../samples/strategies/00-simple-ma-cross.json", "utf8")) as Record<string, unknown>;
  for (const key of Object.keys(SAMPLE_STRATEGY) as (keyof typeof SAMPLE_STRATEGY)[]) expect(file[key], key).toEqual(SAMPLE_STRATEGY[key]);
});
