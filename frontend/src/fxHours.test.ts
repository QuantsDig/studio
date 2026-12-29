import { expect, it } from "vitest";
import { exampleFor, hoursClock, hoursText, readHours, readTime } from "./fxHours";

it("reads a time typed several ways as HH:MM, and nothing past 23:59", () => {
  expect(readTime("9:00")).toBe("09:00");
  expect(readTime("0930")).toBe("09:30");
  expect(readTime("930")).toBe("09:30");
  expect(readTime("24:00")).toBeUndefined();
  expect(readTime("9:60")).toBeUndefined();
});

it("reads the hours typed, the time to close optional, and says why when they cannot be used", () => {
  expect(readHours("9:00", "5:30", "5:30")).toEqual({ entry_jst: [["09:00", "05:30"]], flat_jst: "05:30" });
  expect(readHours("9:00", "15:00", "")).toEqual({ entry_jst: [["09:00", "15:00"]] });
  expect(readHours("9:00", "9:00", "")).toBe("入りの時間帯の始まりと終わりが同じです");
  expect(readHours("9:00", "5:30", "x")).toBe("手じまいの時刻は 5:30 のように時:分で入れます");
});

it("says the hours in words, with 翌 for a span past midnight, and gives NZD pairs the earlier example", () => {
  expect(hoursText({ entry_jst: [["09:00", "05:30"]], flat_jst: "05:30" })).toBe("9:00〜翌5:30に建て、5:30に手じまい");
  expect(hoursText({ entry_jst: [["09:00", "15:00"], ["21:00", "23:00"]] })).toBe("9:00〜15:00・21:00〜23:00に建て");
  const london = { zone: "Europe/London", entry: [["08:00", "16:30"]] as [string, string][], flat: "17:00" };
  expect(`${hoursText(london)}（${hoursClock(london)}）`).toBe("8:00〜16:30に建て、17:00に手じまい（ロンドンの時計（夏時間あり））");
  expect(hoursClock({ flat_jst: "05:30" })).toBe("日本時間");
  expect(hoursText({ flat_jst: "05:30" })).toBe("いつでも建て、5:30に手じまい");
  expect(exampleFor("NZD_USD").key).toBe("0900-0230");
  expect(exampleFor("gmo.fx.usdjpy.m1").key).toBe("0900-0530");
});
