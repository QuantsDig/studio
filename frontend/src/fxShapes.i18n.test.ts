// The names of the shapes the FX screen finds (旧番号 2141): the 20 shapes, their stages, the families, the run and Dow's trend, read in both languages.
import { afterEach, expect, it } from "vitest";
import { FAMILIES, runName, shapeName, stageName, trendName } from "./fxShapes";
import { setLang } from "./i18n";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => setLang("ja"));
const CODES = ["double_top", "double_bottom", "triple_top", "triple_bottom", "head_and_shoulders", "inverse_head_and_shoulders", "stairs_up", "stairs_down", "channel_up", "channel_down",
  "ascending_triangle", "descending_triangle", "symmetric_triangle_up", "symmetric_triangle_down", "wedge_up", "wedge_down", "box_up", "box_down", "broadening_up", "broadening_down"];
const STAGES = ["forming", "ready", "completed", "crossed_provisional", "failed"] as const;

it("keeps the Japanese names as they were", () => {
  expect(shapeName("double_top")).toBe("ダブルトップ");
  expect(shapeName("symmetric_triangle_up")).toBe("対称三角（上げ始まり）");
  expect(stageName("crossed_provisional")).toBe("先端を点に数えると完成の線を越えた");
  expect(FAMILIES.map(f => [f.name, f.short])).toEqual([["トレンドライン・チャネル", "線"], ["反転型", "反転"], ["継続型", "継続"]]);
  expect(runName("up")).toBe("山谷とも切り上げ");
  expect(trendName("neither")).toBe("どちらでもない（山と谷の向きが揃っていない）");
});

it("names every shape, stage, family, run and trend in English with no Japanese and no key showing", () => {
  setLang("en");
  const words = [...CODES.map(shapeName), ...STAGES.map(stageName), ...FAMILIES.flatMap(f => [f.name, f.short]),
    ...(["up", "down", "neither"] as const).map(runName), ...(["up", "down", "neither"] as const).map(trendName)];
  for (const w of words) { expect(written.test(w)).toBe(false); expect(w).not.toMatch(/^fxshp\./); expect(w.length).toBeGreaterThan(0); }
  expect(new Set(CODES.map(shapeName)).size).toBe(CODES.length);
  expect(shapeName("head_and_shoulders")).toBe("Head and shoulders");
  expect(shapeName("channel_down")).toBe("Channel (starting down)");
  expect(stageName("failed")).toBe("Crossed the line that voids it");
  expect(stageName(undefined)).toBe("");
  // A shape this screen does not know shows as the code the answer sent.
  expect(shapeName("new_shape")).toBe("new_shape");
  expect(FAMILIES.map(f => f.name)).toEqual(["Trend lines and channels", "Reversal", "Continuation"]);
  expect(trendName("up")).toBe("Up (higher peaks and valleys)");
});
