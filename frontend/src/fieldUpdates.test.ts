import { expect, it } from "vitest";

// A field's change must read the typed value when the change comes, not inside a state updater (`setX(x => ({ ...x, a: e.target.value }))`).
// React runs such an updater later when the screen still has another change to draw (a busy machine, an answer arriving), and by then
// it has put the field back to the value it last drew, so the typed value was lost (2026-12-04: Strategies.test.tsx "evaluates every
// instrument with the parameter values typed…" failed about 1 in 15 runs under load with the $p field back at 14).
it("reads no field's value inside a state updater", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readdirSync, readFileSync } = await import("node:fs");
  const late = /set[A-Za-z]+\(\s*\(?[a-z]+\)?\s*=>[^\n]*\be\.(target|currentTarget)\.(value|checked)/;
  const found = (readdirSync("src") as string[])
    .filter(f => f.endsWith(".tsx") && !f.includes(".test."))
    .flatMap(f => (readFileSync(`src/${f}`, "utf8") as string).split("\n").flatMap((line, i) => late.test(line) ? [`${f}:${i + 1}`] : []));
  expect(found).toEqual([]);
});
