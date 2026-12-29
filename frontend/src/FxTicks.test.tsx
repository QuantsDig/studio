import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import FxTicksPanel, { sizeText, stateText } from "./FxTicks";
import type { FxTickCapture } from "./api";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

type Call = { method: string; url: string; body?: unknown };
function serve(get: [number, unknown], put?: (body: unknown) => [number, unknown]) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url: String(url), body });
    if (String(url) === "/api/fx/follow") return new Response(JSON.stringify({ error: { code: "FX_FOLLOW_UNAVAILABLE", message: "no" } }), { status: 404, headers: { "content-type": "application/json" } });
    if (String(url) === "/api/fx/pairs") return new Response(JSON.stringify({ pairs: ["USD_JPY", "EUR_JPY", "GBP_JPY", "AUD_JPY"].map(pair => ({ pair, held: true })), max_bars: 0, elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
    const [status, value] = method === "GET" ? get : put ? put(body) : [404, { error: { code: "NOT_FOUND", message: "no" } }];
    return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
  }));
  return calls;
}
const never: FxTickCapture = { capturing: false, pairs: null, started: null, stopped: null, stopped_at: null, bytes: 0, max_bytes: 10 * 2 ** 30, max_days: 365, max_pairs: 3, pruned: null };
const DAY = 86_400_000, T = Date.UTC(2026, 11, 5, 1);

it("starts with the pairs chosen, with human_confirmed and no days, and at most three pairs", async () => {
  const calls = serve([200, never], body => [200, { ...never, capturing: true, pairs: (body as { pairs: string[] }).pairs, started: T, bytes: 1234 }]);
  render(<FxTicksPanel />);
  expect(await screen.findByText("書き留めていません")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "始める…" }));
  expect(await screen.findByLabelText("AUD/JPY")).toBeDisabled();
  fireEvent.click(screen.getByLabelText("GBP/JPY"));
  expect(screen.queryByLabelText("書き留める日数")).toBeNull();
  expect(calls.filter(c => c.method === "PUT")).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "USD/JPY・EUR/JPY を書き留める" }));
  await waitFor(() => expect(screen.getByText(/書き留めています: USD\/JPY・EUR\/JPY/)).toBeTruthy());
  expect(calls.filter(c => c.method === "PUT")).toEqual([{ method: "PUT", url: "/api/fx/ticks/capture", body: { human_confirmed: true, pairs: ["USD_JPY", "EUR_JPY"] } }]);
  expect(screen.getByRole("button", { name: "書き留めを止める" })).toBeTruthy();
});

it("stops when asked and says why it ended; the size stays", async () => {
  const going = { ...never, capturing: true, pairs: ["USD_JPY"], started: T, bytes: 52_400_000, pruned: { at: T + DAY, files: 3, bytes: 2_100_000 } };
  const calls = serve([200, going], () => [200, { ...going, capturing: false, stopped: "STOPPED", stopped_at: T + DAY }]);
  render(<FxTicksPanel />);
  expect(await screen.findByText(/ファイルの合計: 52 MB \/ 上限 10\.7 GB・365日分を残します/)).toBeTruthy();
  expect(screen.getByText(/古い日を消しました: 3ファイル・2\.1 MB/)).toBeTruthy();
  expect(screen.getByText(/365日より古い日のファイルと、上限を超えた分を古い日から消します/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "書き留めを止める" }));
  await waitFor(() => expect(screen.getByText(/止まっています（止めました/)).toBeTruthy());
  expect(calls.find(c => c.method === "PUT")?.body).toEqual({ human_confirmed: true, stop: true });
});

it("says it is shown on the Service's own machine only, from elsewhere", async () => {
  serve([403, { error: { code: "LAN_LOCAL_ONLY", message: "no" } }]);
  render(<FxTicksPanel />);
  expect(await screen.findByText(/自宅LANの端末からは見られません/)).toBeTruthy();
  expect(screen.queryByRole("button")).toBeNull();
});

it("says each reason it ended in words", () => {
  const ended = (stopped: string) => stateText({ ...never, pairs: ["USD_JPY"], started: T, stopped, stopped_at: T + 1000 });
  expect(ended("BEHIND")).toContain("書き込みが追いつかず止めました");
  expect(ended("WRITE_FAILED")).toContain("ファイルに書けず止めました");
  expect(ended("FULL")).toContain("今日の分だけで上限に届きました");
  expect(ended("UNTIL")).toContain("決めた日数を過ぎました");
  expect(ended("SOMETHING_NEW")).toContain("SOMETHING_NEW");
});

it("says sizes in MB", () => {
  expect(sizeText(1_234_567)).toBe("1.2 MB");
  expect(sizeText(52_400_000)).toBe("52 MB");
  expect(sizeText(10 * 2 ** 30)).toBe("10.7 GB");
});
