import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { ScreenHelp } from "./ScreenHelp";
import { docsHref } from "./handbookWeb";

it("opens the handbook at its one fixed address on the site, with no version in it", () => {
  expect(docsHref("index")).toBe("https://quantsdig.com/docs/index.html");
  expect(docsHref("02-data", "通知と-AI")).toBe(`https://quantsdig.com/docs/02-data.html#${encodeURIComponent("通知と-AI")}`);
  render(<ScreenHelp path="/operations" />);
  const link = screen.getByRole("link", { name: /この画面の説明/ });
  expect(link.getAttribute("href")).toMatch(/^https:\/\/quantsdig\.com\/docs\/07-operations\.html#/);
  expect(link).toHaveAttribute("target", "_blank");
  expect(link.getAttribute("title")).toContain("ネットにつながっている必要があります");
});
