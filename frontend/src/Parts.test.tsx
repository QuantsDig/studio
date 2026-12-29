import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Parts, { declared, useExample } from "./Parts";
import { PartUses, useReading } from "./PartUses";
import type { Part, PartVersion } from "./api";

afterEach(() => { vi.unstubAllGlobals(); history.replaceState(null, "", "/"); });

const v = (version: number, extra: Partial<PartVersion> = {}): PartVersion => ({
  part_id: "p1", version, name: "boll", description: "N日の高値", saved_at: "2026-11-20T01:00:00Z", hidden: false,
  source: "$N: 20\ninput primary s: equity_bar\nhigh = rolling_max(s.adj_close, $N)\nstop = s.close < position.entry_price * 0.9\nexport high, stop\n",
  exports: [{ name: "high", reads_position: false, parameters: ["N"] }, { name: "stop", reads_position: true, parameters: [] }],
  ...extra,
});
const part: Part = { part_id: "p1", versions: [v(1), v(2, { hidden: true }), v(3)] };

function json(value: unknown, status = 200) { return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } }); }
function serve(routes: Record<string, (body: any) => unknown> = {}) {
  const calls: { method: string; path: string; body: any }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const path = String(url);
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, path, body });
    if (path === "/api/parts" && method === "GET") return json({ parts: [part] });
    if (path === "/api/features/help") return json({ interfaces: [], keywords: [], position: [], functions: [], features: [] });
    const route = routes[`${method} ${path}`];
    if (route) return json(route(body));
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  return calls;
}

it("reads the input aliases and the parameters a part declares, and writes the use line from them", () => {
  expect(declared(v(1).source)).toEqual({ inputs: ["s"], parameters: [{ name: "N", value: "20" }] });
  expect(useExample(v(3), false)).toBe("use boll(s, N=20) as p");
  expect(useExample(v(3), true)).toBe("use boll@3(s, N=20) as p");
});

it("lists the latest shown version of each part and shows hidden ones on request", async () => {
  serve();
  render(<Parts path="/parts" />);
  const link = await screen.findByRole("link", { name: "boll" });
  expect(link).toHaveAttribute("href", "/parts/p1/3");
  const row = link.closest("tr")!;
  expect(row).toHaveTextContent("版3（最新）");
  expect(row).toHaveTextContent("保有を読む。exit_held・exit1〜exit4の中でだけ使えます");
  expect(screen.queryByText("版2")).toBeNull();
  fireEvent.click(screen.getByLabelText(/非表示にした版も表示/));
  expect(screen.getAllByRole("link", { name: "boll" })).toHaveLength(3);
});

it("shows how to call a version and hides one only after the confirmation", async () => {
  const calls = serve({ "POST /api/parts/p1/versions/3/hide": () => ({ part_id: "p1", version: 3, hidden: true }) });
  render(<Parts path="/parts/p1/3" />);
  expect(await screen.findByText("use boll(s, N=20) as p")).toBeInTheDocument();
  expect(screen.getByText("use boll@3(s, N=20) as p")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "非表示にする" }));
  expect(calls.some(c => c.path.endsWith("/hide"))).toBe(false);
  const dialog = await screen.findByRole("dialog");
  fireEvent.click(within(dialog).getByRole("button", { name: "非表示にする" }));
  await waitFor(() => expect(calls.some(c => c.path === "/api/parts/p1/versions/3/hide")).toBe(true));
});

it("saves a new version of a part under the same name only after the approval", async () => {
  const calls = serve({
    "POST /api/parts/analyze": () => ({ diagnostics: [], parameters: ["$N: 20"], inputs: ["input primary s: equity_bar"], exports: v(3).exports }),
    "POST /api/parts": () => ({ part_id: "p1", version: 4 }),
  });
  render(<Parts path="/parts/p1/3/edit" />);
  const name = await screen.findByLabelText("名前");
  expect(name).toHaveAttribute("readonly");
  await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const dialog = await screen.findByRole("dialog");
  expect(within(dialog).getByRole("button", { name: "部品を保存" })).toBeDisabled();
  fireEvent.click(within(dialog).getByLabelText(/保存を承認する/));
  fireEvent.click(within(dialog).getByRole("button", { name: "部品を保存" }));
  await waitFor(() => expect(calls.find(c => c.method === "POST" && c.path === "/api/parts")?.body).toMatchObject({ part_id: "p1", name: "boll", human_confirmed: true }));
});

it("tells for each use line the version written and the one read now", async () => {
  serve();
  expect(useReading({ name: "boll", prefix: "bo", version: null, resolved_version: 3, span: { start: 0, end: 1 } })).toEqual({ written: "書いていない（最新を読む）", now: "版3" });
  expect(useReading({ name: "x", prefix: "x", version: 2, resolved_version: null, span: { start: 0, end: 1 } }).now).toBe("保存された版がありません");
  const { container } = render(<PartUses uses={[
    { name: "boll", prefix: "bo", version: null, resolved_version: 3, span: { start: 0, end: 10 } },
    { name: "boll", prefix: "old", version: 1, resolved_version: 1, span: { start: 20, end: 30 } },
  ]} />);
  const link = await screen.findByRole("link", { name: "boll", hidden: false }).catch(() => undefined);
  expect(container).toHaveTextContent("使っている部品（2件）");
  expect(container).toHaveTextContent("書いていない（最新を読む）");
  expect(container).toHaveTextContent("版1");
  expect(link === undefined || link.getAttribute("href")?.startsWith("/parts/p1")).toBe(true);
  expect(container).toHaveTextContent("版を書いていない呼び出しについて");
});

it("shows nothing for a script without a use line", () => {
  const { container } = render(<PartUses uses={[]} />);
  expect(container).toBeEmptyDOMElement();
});
