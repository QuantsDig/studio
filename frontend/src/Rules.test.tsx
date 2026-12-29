import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import Rules, { forgetRules, forReaders, measuredOn, RuleLink } from "./Rules";
import { forScreen, withoutLocalPaths } from "./rulesText";
import type { RuleRow, Rules as RulesDoc } from "./api";

const row = (over: Partial<RuleRow> & { id: string }): RuleRow => ({
  kind: over.id.startsWith("K") ? "approximation" : "convention",
  title: `題${over.id}`, status: "現行", scope: ["Backtest"], engine: `扱い${over.id}`, sources: "quantity-engine.md 4.1", warnings: [], ...over,
});
const doc: RulesDoc = {
  version: "build-1", title: "既知の近似と規約",
  intro: "**種別**: `近似` = 現実とずれる。\n- ID: K と R\n- 状態: 6つ",
  rows: [
    row({ id: "K1", status: "対応済み", status_note: "ユーザー決定 2026-11-10", scope: ["Backtest", "Paper"], reality: "ストップ高は約定しない",
      direction: "【推測】約定できない買いが数えられる。", measurement: "【事実】買い7件（2026-11-10、100万円）。",
      sources: "メモ「一字」(2026-11-10、/mnt/project-files/一字.md)",
      warnings: [{ name: "limit_day_unfilled", note: "判断の内訳", planned: false }, { name: null, note: "専用の警告（名前は未決）", planned: true }] }),
    row({ id: "K3", status: "未対応", status_note: "方針待ち", scope: ["QQL"], reality: "親会社株になる", measurement: "【事実】未解消3件（2026-11-12）。",
      warnings: [{ name: "unquoted_holdings", note: null, planned: false }] }),
    row({ id: "R1", scope: ["全体"], warnings: [] }),
    row({ id: "R13", scope: ["Backtest", "Paper"], warnings: [{ name: "unquoted_holdings", note: null, planned: false }, { name: "future_name", note: null, planned: true }] }),
  ],
};

beforeEach(() => {
  forgetRules();
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(doc), { status: 200 })));
  vi.stubGlobal("scrollTo", vi.fn());
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => { vi.unstubAllGlobals(); history.replaceState(null, "", "/"); });

const ids = () => screen.getAllByRole("button", { name: /を(開く|閉じる)$/ }).map(b => b.textContent);

it("lists every row in the id order with counts, and the text as written", async () => {
  render(<Rules />);
  await screen.findByText("4件");
  expect(ids()).toEqual(["K1", "K3", "R1", "R13"]);
  expect(document.querySelector(".rules-not-advice")).toHaveTextContent("将来の成果を示すものではありません");
  expect(screen.queryByText(/build-1/)).toBeNull();
  expect(screen.getByRole("button", { name: "すべて 4" })).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("button", { name: "規約 2" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "未対応 1" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Paper 2" })).toBeInTheDocument();
  expect(screen.getByText("ストップ高は約定しない")).toBeInTheDocument();
  // The introduction: a list and the code drawn from its form.
  expect(screen.getByText("近似", { selector: "code" })).toBeInTheDocument();
  expect(screen.getByText("6つ", { exact: false })).toBeInTheDocument();
});

it("puts the rows to read before a result at the top, in the chosen order, with the ledger's words only when one is opened", async () => {
  render(<Rules />);
  const section = await screen.findByRole("region", { name: /試算の結果を読む前に（2点）/ });
  // Only the chosen rows the ledger has (R1, K1 here; K10, R19 and K8 are not in this document), R1 first.
  expect(within(section).getAllByRole("button").map(b => b.textContent)).toEqual(["R1 題R1（現行）", "K1 題K1（対応済み）"]);
  expect(within(section).queryByText(/ストップ高は約定しない/)).not.toBeInTheDocument();
  fireEvent.click(within(section).getByRole("button", { name: /K1/ }));
  expect(within(section).getByRole("button", { name: /K1/ })).toHaveAttribute("aria-expanded", "true");
  expect(within(section).getByText(/ストップ高は約定しない/)).toBeInTheDocument();
  expect(within(section).getByText(/ユーザー決定 2026-11-10/)).toBeInTheDocument();
  expect(within(section).getByRole("link", { name: "K1の行を一覧で開く" })).toHaveAttribute("href", "#K1");
  // The list below is whole: the five are a way in, not a filter.
  expect(ids()).toEqual(["K1", "K3", "R1", "R13"]);
});

it("filters by kind, state and scope without changing the order of the rest", async () => {
  render(<Rules />);
  await screen.findByRole("status", { name: "" });
  fireEvent.click(screen.getByRole("button", { name: "規約 2" }));
  expect(ids()).toEqual(["R1", "R13"]);
  expect(screen.getByRole("status", { name: "" })).toHaveTextContent("2件を表示（全4件）");
  fireEvent.click(screen.getByRole("button", { name: "Paper 2" }));
  expect(ids()).toEqual(["R13"]);
  fireEvent.click(screen.getByRole("button", { name: "未対応 1" }));
  expect(screen.getByText("この条件に当たる行はありません。")).toBeInTheDocument();
  // 「すべて」 clears the kind only; the other chips toggle off by themselves.
  fireEvent.click(screen.getByRole("button", { name: "すべて 4" }));
  fireEvent.click(screen.getByRole("button", { name: "Paper 2" }));
  expect(ids()).toEqual(["K3"]);
  fireEvent.click(screen.getByRole("button", { name: "未対応 1" }));
  expect(ids()).toEqual(["K1", "K3", "R1", "R13"]);
});

it("opens a row to show the items it has, with the labels, and leaves out the ones it lacks", async () => {
  render(<Rules />);
  await screen.findByRole("status", { name: "" });
  fireEvent.click(screen.getByRole("button", { name: "K1 題K1を開く" }));
  const detail = document.getElementById("rule-K1-detail")!;
  expect(within(detail).getByText("【推測】")).toHaveClass("rules-label-guess");
  expect(within(detail).getByText("【事実】")).toHaveClass("rules-label-fact");
  expect(detail).toHaveTextContent("約定できない買いが数えられる。");
  expect(detail).toHaveTextContent("ユーザー決定 2026-11-10");
  // The memo keeps its name and day; the path of the shared folder (on the writers' machine) is left out, and nothing is a link.
  expect(within(detail).queryByRole("link")).toBeNull();
  expect(detail).toHaveTextContent("メモ「一字」(2026-11-10)");
  expect(detail).not.toHaveTextContent("/mnt/project-files");
  expect(within(detail).getByText("limit_day_unfilled")).toBeInTheDocument();
  expect(detail).toHaveTextContent("専用の警告（名前は未決）");
  fireEvent.click(screen.getByRole("button", { name: "R1 題R1を開く" }));
  const plain = document.getElementById("rule-R1-detail")!;
  expect(plain).not.toHaveTextContent("偏りの向き");
  expect(plain).not.toHaveTextContent("測定");
  expect(plain).toHaveTextContent("なし");
});

it("opens and marks the row named by the address, even under a filter", async () => {
  history.replaceState(null, "", "/rules#R13");
  render(<Rules />);
  await waitFor(() => expect(document.getElementById("rule-R13-detail")).not.toBeNull());
  expect(document.getElementById("R13")).toHaveClass("rules-row-target");
  expect(Element.prototype.scrollIntoView).toHaveBeenCalled();
});

it("orders by the newest measured day on request, rows without one after, in the id order", async () => {
  render(<Rules />);
  await screen.findByRole("status", { name: "" });
  fireEvent.click(screen.getByRole("button", { name: "測った日が新しい順" }));
  expect(ids()).toEqual(["K3", "K1", "R1", "R13"]);
  expect(measuredOn(doc.rows[0])).toBe("2026-11-10");
  expect(measuredOn(doc.rows[2])).toBe("");
});

it("says why when the ledger can not be read", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "INTERNAL", message: "failed" } }), { status: 500 })));
  render(<Rules />);
  expect(await screen.findByRole("alert")).toHaveTextContent("failed");
});

it("RuleLink names every row that points to a warning, and nothing for a planned or unknown name", async () => {
  render(<><p data-testid="a">注意<RuleLink warning="unquoted_holdings" /></p><p data-testid="b">x<RuleLink warning="future_name" /></p><p data-testid="c">y<RuleLink warning="nothing" /></p></>);
  const a = screen.getByTestId("a");
  await waitFor(() => expect(a).toHaveTextContent("（前提とルール K3・R13）"));
  expect(within(a).getByRole("link", { name: "K3" })).toHaveAttribute("href", "/rules#K3");
  expect(screen.getByTestId("b")).toHaveTextContent(/^x$/);
  expect(screen.getByTestId("c")).toHaveTextContent(/^y$/);
});

it("leaves out the places on the writers' machines, and the brackets they leave empty", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const doc = readFileSync("../docs/spec/known-limits.md", "utf8") as string;
  const shown = withoutLocalPaths(doc);
  expect(shown).not.toMatch(/\/mnt\/project-files|\/private\/tmp|~\/|project files/);
  expect(shown).not.toMatch(/\(\s*\)|（\s*）|\(、|、\)/);
  expect(withoutLocalPaths("測定メモ「一字の日」(2026-11-10、/mnt/project-files/一字の日.md)。"))
    .toBe("測定メモ「一字の日」(2026-11-10)。");
  expect(withoutLocalPaths("qql.md 2.11c、設計メモ `/mnt/project-files/design/x/README.md` 7章。")).toBe("qql.md 2.11c、設計メモ 7章。");
  expect(withoutLocalPaths("メモ(レビュー・本番、2026-11-10、Macの /private/tmp/claude-501/d1/)")).toBe("メモ(レビュー・本番、2026-11-10)");
  expect(withoutLocalPaths("研究側の測定（`~/qrp-bench/2026-12-04/`）。")).toBe("研究側の測定。");
  expect(withoutLocalPaths("qql.md 2.11b、project files の `design/a/README.md`。")).toBe("qql.md 2.11b。");
});

it("shows readers no developers' file names: the document's own upkeep and the Service's reading are left out", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const doc = readFileSync("../docs/spec/known-limits.md", "utf8") as string;
  const intro = doc.split("\n---\n")[0];
  const shown = forReaders(intro);
  expect(shown).toContain("**種別**");
  expect(shown).not.toMatch(/AGENTS\.md|rules\.rs|追記の規則|この文書の位置づけ/);
  // The rows the screen shows say the invariants in words, not by the developers' file.
  const rows = doc.split("\n---\n").slice(1).join("\n");
  expect(rows).not.toMatch(/AGENTS\.md/);
});

it("says no design document's name and no part's name in a row's running text; the 出典 keeps the names", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const doc = readFileSync("../docs/spec/known-limits.md", "utf8") as string;
  const running = doc.split("\n").filter(l => /^- (種別|エンジンの扱い|現実|偏りの向き|測定):/.test(l));
  expect(running.length).toBeGreaterThan(100);
  for (const line of running) {
    const shown = forScreen(line);
    expect(shown, line).not.toMatch(/[\w-]\.md\b|\bService\b|Data Plane/);
    expect(shown, line).not.toMatch(/\(\s*\)|（\s*）|〔\s*〕|[(（][、。]|[、。][)）]|。。|、、|・\)|・）/);
  }
  expect(forScreen("始値で約定する（quantity-engine.md 4.2a）。")).toBe("始値で約定する。");
  expect(forScreen("QQL（画面「為替」のシグナル、qql.md 2.9b・2.9e）")).toBe("QQL（画面「為替」のシグナル）");
  expect(forScreen("読む（data.md 4.17、dsl.md「信用取引残高」）。取得元")).toBe("読む。取得元");
  expect(forScreen("理由 `X`。population.md 規則10。Backtest")).toBe("理由 `X`。Backtest");
  expect(forScreen("記録した時刻は Service が初めて見た時刻。Data Planeの価格行")).toBe("記録した時刻はアプリが初めて見た時刻。保存したデータの価格行");
});

/** 検証 2026-12-22: the public demo has the made-up pair alone, and the ledger is the whole app's. */
it("says on the public demo what the demo has, and leaves out the rows to read first (they are of stocks)", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  setPublicDemo(true);
  try {
    render(<Rules />);
    expect(await screen.findByRole("note")).toHaveTextContent("公開デモで試せるのは、架空のペア DIG/JPY の足と、為替の Strategy の試算だけです。");
    expect(screen.queryByRole("heading", { name: /試算の結果を読む前に/ })).toBeNull();
  } finally { setPublicDemo(false); }
});
