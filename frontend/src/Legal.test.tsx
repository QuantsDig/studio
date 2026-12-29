import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App";
import { ConsentScreen, LegalSection, LegalText } from "./Legal";
import type { Consent } from "./api";

afterEach(() => { vi.unstubAllGlobals(); });

const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const docs = (version = "2026-12-12", agreed: Consent["documents"][number]["agreed"] = null): Consent["documents"] => [
  { id: "terms", title: "利用条件", version, text: "version: 2026-12-12\n# 利用条件\n\n1. **目的**: 検証の道具です。\n2. 自己責任。\n", agreed },
  { id: "privacy", title: "データの取り扱い", version, text: "## 外へ出る通信\n\n| 宛先 | 送るもの |\n|---|---|\n| api.jquants.com | キー |\n", agreed },
];

it("draws the documents' headings, lists and tables, without the version line", () => {
  render(<LegalText text={docs()[0].text + "\n" + docs()[1].text} />);
  expect(screen.queryByText(/version:/)).toBeNull();
  expect(screen.getByRole("heading", { name: "利用条件" })).toBeInTheDocument();
  expect(screen.getByText("目的").tagName).toBe("STRONG");
  expect(screen.getByRole("columnheader", { name: "宛先" })).toBeInTheDocument();
  expect(screen.getByRole("cell", { name: "api.jquants.com" })).toBeInTheDocument();
});

it("agrees to the versions read, only once the box is ticked", async () => {
  const sent: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: string, init?: RequestInit) => { sent.push(JSON.parse(String(init?.body))); return json({ needed: false, documents: docs("2026-12-12", { version: "2026-12-12", at: "2026-12-09T00:00:00Z" }) }); }));
  const agreed = vi.fn();
  render(<ConsentScreen consent={{ needed: true, documents: docs() }} agreed={agreed} />);
  const button = screen.getByRole("button", { name: "同意して始める" });
  expect(button).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox", { name: /「利用条件」と「データの取り扱い」を読み、同意します/ }));
  fireEvent.click(button);
  await waitFor(() => expect(agreed).toHaveBeenCalled());
  expect(sent).toEqual([{ agree: [{ document: "terms", version: "2026-12-12" }, { document: "privacy", version: "2026-12-12" }] }]);
});

it("reads the documents again when their version changed while the screen was open", async () => {
  vi.stubGlobal("fetch", vi.fn(async (_url: string, init?: RequestInit) => init?.method === "POST"
    ? json({ error: { code: "CONSENT_VERSION", message: "版が違います" } }, 409)
    : json({ needed: true, documents: docs("2026-12-13") })));
  render(<ConsentScreen consent={{ needed: true, documents: docs() }} agreed={vi.fn()} />);
  fireEvent.click(screen.getByRole("checkbox"));
  fireEvent.click(screen.getByRole("button", { name: "同意して始める" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("読んでいる間に文書の版が変わりました");
  expect(screen.getAllByText("版 2026-12-13")).toHaveLength(2);
  expect(screen.getByRole("checkbox")).not.toBeChecked();
});

it("says a document changed since the version agreed to", () => {
  render(<ConsentScreen consent={{ needed: true, documents: docs("2026-12-20", { version: "2026-12-12", at: "2026-12-09T00:00:00Z" }) }} agreed={vi.fn()} />);
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("利用条件とデータの取り扱いが変わりました");
  expect(screen.getAllByText(/前の版 2026-12-12 に同意済み/)).toHaveLength(2);
});

it("shows only the consent until it is given, then the screens", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  let needed = true;
  const writes: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    if (init?.method && init.method !== "GET" && url !== "/api/consent") writes.push(url);
    if (url === "/api/consent") {
      if (init?.method === "POST") needed = false;
      return json({ needed, documents: docs("2026-12-12", needed ? null : { version: "2026-12-12", at: "2026-12-09T00:00:00Z" }) });
    }
    if (url === "/api/providers") return json({ providers: [] });
    if (url === "/api/fx/pairs") return json({ pairs: [], max_bars: 0, elapsed_ms: 0 });
    if (url.startsWith("/api/strategies")) return json({ strategies: [] });
    return json({ demo: false, jquants: { credential: "MISSING", rate_limit_per_minute: null, rate_limit_error: null, connection: null, daily: { enabled: false }, daily_hour_jst: 19, daily_compute_hour_jst: 1, coverage: null }, boj: { connection: null, coverage: null }, settings: null, tasks: [] });
  }));
  render(<App />);
  expect(await screen.findByRole("heading", { name: "Quants Dig Studio を使う前に" })).toBeInTheDocument();
  expect(screen.queryByRole("navigation", { name: "メインナビゲーション" })).toBeNull();
  // Nothing is written before the consent.
  expect(writes).toEqual([]);
  fireEvent.click(screen.getByRole("checkbox"));
  fireEvent.click(screen.getByRole("button", { name: "同意して始める" }));
  expect(await screen.findByRole("navigation", { name: "メインナビゲーション" })).toBeInTheDocument();
});

it("tells in the data settings which versions were agreed to, and links to them", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json({ needed: false, documents: docs("2026-12-12", { version: "2026-12-12", at: "2026-12-09T00:00:00Z" }) })));
  render(<LegalSection />);
  const section = screen.getByRole("region", { name: "利用条件とデータの取り扱い" });
  expect(await within(section).findByText("利用条件 版 2026-12-12（同意済み）・データの取り扱い 版 2026-12-12（同意済み）")).toBeInTheDocument();
  expect(within(section).getByRole("link", { name: "全文を読む" })).toHaveAttribute("href", "/legal");
});

it("draws the real terms as one numbered list of every item, and the real data handling with its contact", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const terms = readFileSync("../docs/legal/terms.md", "utf8") as string;
  const privacy = readFileSync("../docs/legal/privacy.md", "utf8") as string;
  const numbered = (terms.match(/^\d+\. /gm) ?? []).length;
  const { container, unmount } = render(<LegalText text={terms} />);
  // Items set apart by blank lines are one list counted from 1, not lists of one item each numbered 1.
  const lists = container.querySelectorAll("ol");
  expect(lists).toHaveLength(1);
  expect(lists[0].getAttribute("start")).toBe("1");
  expect(lists[0].querySelectorAll(":scope > li")).toHaveLength(numbered);
  expect(container.textContent).toContain("© 2026 Squalo");
  expect(container.textContent).toContain("contact@quantsdig.com");
  expect(container.textContent).not.toMatch(/^---|document: terms/m);
  unmount();
  const p = render(<LegalText text={privacy} />);
  expect(p.container.querySelector("table")).not.toBeNull();
  expect(p.container.textContent).toMatch(/連絡/);
  expect(p.container.textContent).not.toContain("**");
});

it("leaves out the document's own heading where the screen heads it with the same title", () => {
  const { container } = render(<LegalText text={"# 利用条件\n\n本文。\n"} title="利用条件" />);
  expect(container.querySelector("h2")).toBeNull();
  expect(container.textContent).toBe("本文。");
});
