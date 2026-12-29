import { expect, it } from "vitest";
import { PRODUCT_NAME, SHORT_NAME } from "./brand";

// The frontend has no Node typings (it is a browser build); the test itself runs in Node, from `frontend/` (as theme.test.ts).
type Entry = { name: string; isDirectory: () => boolean };
// @ts-expect-error node:fs has no types here
const fs: { readFileSync: (path: string, enc: string) => string; readdirSync: (path: string, o: { withFileTypes: true }) => Entry[] } = await import("node:fs");

const sources = (dir: string): string[] => fs.readdirSync(dir, { withFileTypes: true }).flatMap((e: Entry) => {
  const p = `${dir}/${e.name}`;
  return e.isDirectory() ? sources(p) : /\.(ts|tsx)$/.test(e.name) && !/\.test\.(ts|tsx)$/.test(e.name) ? [p] : [];
});

it("names the product the way the naming rule says", () => {
  expect(PRODUCT_NAME).toBe("Quants Dig Studio");
  expect(SHORT_NAME).toBe("QuantsDig");
});

/** A source without its comments: what the screen can show. */
const code = (file: string) => fs.readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/.*$/gm, "$1");

it("shows no old name: \"QRP\" is left only in comments and the QRP_* variables", () => {
  const found = sources("src").flatMap(file => {
    return code(file).split("\n").filter((line: string) => /QRP(?!_)/.test(line)).map((line: string) => `${file}: ${line.trim()}`);
  });
  expect(found).toEqual([]);
  // "Quants Studio" is never the short form (it reads as another registered name).
  expect(sources("src").filter(file => /Quants Studio/.test(code(file)))).toEqual([]);
});
