import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import { DemoDrafts } from "./DemoDrafts";
import { setLang } from "./i18n";

beforeEach(() => window.localStorage.clear());
afterEach(() => { cleanup(); setLang("ja"); window.localStorage.clear(); });

it("says where the draft is kept, and offers to remove it only while one is kept", () => {
  render(<DemoDrafts />);
  expect(screen.getByText(/このブラウザの中にだけ下書きとして残ります。サーバーには保存しません。/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "このブラウザの下書きを消す" })).toBeNull();
});

it("removes the drafts after one question, and nothing else of the browser's storage", () => {
  window.localStorage.setItem("qrp.strategy.draft.new", "{}");
  window.localStorage.setItem("qrp.strategy.draft.s1/2", "{}");
  window.localStorage.setItem("qrp.lang", "en");
  window.localStorage.setItem("qrp.menu", "open");
  render(<DemoDrafts />);
  fireEvent.click(screen.getByRole("button", { name: "このブラウザの下書きを消す" }));
  // Asked first: nothing is removed yet, and "やめる" leaves everything as it was.
  expect(screen.getByRole("alert").textContent).toContain("元に戻せません");
  expect(window.localStorage.getItem("qrp.strategy.draft.new")).toBe("{}");
  fireEvent.click(screen.getByRole("button", { name: "やめる" }));
  expect(window.localStorage.getItem("qrp.strategy.draft.new")).toBe("{}");
  expect(screen.getByRole("button", { name: "このブラウザの下書きを消す" })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "このブラウザの下書きを消す" }));
  fireEvent.click(screen.getByRole("button", { name: "消す" }));
  expect(window.localStorage.getItem("qrp.strategy.draft.new")).toBeNull();
  expect(window.localStorage.getItem("qrp.strategy.draft.s1/2")).toBeNull();
  expect(window.localStorage.getItem("qrp.lang")).toBe("en");
  expect(window.localStorage.getItem("qrp.menu")).toBe("open");
  expect(screen.getByRole("status").textContent).toBe("下書きを消しました。");
  expect(screen.queryByRole("button", { name: "このブラウザの下書きを消す" })).toBeNull();
});

it("says the same in English", () => {
  setLang("en");
  window.localStorage.setItem("qrp.strategy.draft.new", "{}");
  render(<DemoDrafts />);
  expect(screen.getByText(/stays only inside this browser as a draft/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Remove the drafts in this browser" }));
  fireEvent.click(screen.getByRole("button", { name: "Remove" }));
  expect(window.localStorage.getItem("qrp.strategy.draft.new")).toBeNull();
  expect(screen.getByRole("status").textContent).toBe("The drafts were removed.");
});
