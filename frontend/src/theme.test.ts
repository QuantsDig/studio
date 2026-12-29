import { afterEach, expect, it } from "vitest";
import { darkTone, isDark, setTheme, tone } from "./theme";

afterEach(() => { setTheme("system"); localStorage.clear(); });

// The frontend has no Node typings (it is a browser build); the test itself runs in Node, from `frontend/` (as ruleTypes.test.ts).
// @ts-expect-error node:fs has no types here
const fs: { readFileSync: (path: string, enc: string) => string; readdirSync: (path: string) => string[] } = await import("node:fs");
const css = fs.readFileSync("src/styles.css", "utf8");
const block = (from: string) => { const i = css.indexOf(from); return css.slice(i, css.indexOf("\n}", css.indexOf("--c-", i))); };
const tokens = (text: string): Record<string, string> => Object.fromEntries([...text.matchAll(/--c-([0-9a-f]{6}): (#[0-9a-f]{6});/g)].map(m => [m[1], m[2]]));

it("gives every colour token of the page CSS its light value, and on the dark page the dark tone of it", () => {
  const light = tokens(block("/* The colours written in the page CSS"));
  const dark = tokens(block(':root[data-theme="dark"]'));
  const system = tokens(block("@media (prefers-color-scheme: dark)"));
  expect(Object.keys(light).length).toBeGreaterThan(40);
  for (const [h, v] of Object.entries(light)) {
    expect(v).toBe(`#${h}`);
    expect(dark[h]).toBe(darkTone(v));
    expect(system[h]).toBe(darkTone(v));
  }
});

it("defines every colour token the screens use", () => {
  const light = tokens(block("/* The colours written in the page CSS"));
  const used = fs.readdirSync("src").filter(f => /\.(css|tsx?)$/.test(f) && !f.includes(".test.")).flatMap(f => [...fs.readFileSync(`src/${f}`, "utf8").matchAll(/var\(--c-([0-9a-f]{6})\)/g)].map(m => m[1]));
  expect(used.length).toBeGreaterThan(100);
  expect([...new Set(used)].filter(h => !light[h])).toEqual([]);
});

it("keeps the choice on this device and on the page, and draws a canvas in the dark tones only on the dark page", () => {
  setTheme("dark");
  expect(document.documentElement.dataset.theme).toBe("dark");
  expect(localStorage.getItem("qrp.theme")).toBe("dark");
  expect(isDark()).toBe(true);
  expect(tone("#fff")).toBe("#161d29");
  expect(tone("#111827")).toBe("#e8ecf2");
  expect(tone("rgba(49,92,155,.45)")).toMatch(/^rgba\(\d+,\d+,\d+,\.45\)$/);
  setTheme("light");
  expect(tone("#315c9b")).toBe("#315c9b");
  setTheme("system");
  expect(document.documentElement.dataset.theme).toBeUndefined();
  expect(localStorage.getItem("qrp.theme")).toBeNull();
});

it("lifts a dark line colour to read on the dark surface and keeps its hue; turns a pale one dark", () => {
  const l = (c: string) => { const [r, g, b] = [1, 3, 5].map(i => parseInt(c.slice(i, i + 2), 16) / 255); return (Math.max(r, g, b) + Math.min(r, g, b)) / 2; };
  for (const c of ["#315c9b", "#1f6fb5", "#d9731a", "#6b4c9a", "#3b4453"]) expect(l(darkTone(c))).toBeGreaterThanOrEqual(.58);
  expect(l(darkTone("#e5e7eb"))).toBeLessThan(.25);
});
