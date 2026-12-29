import { afterEach, expect, test, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { BenchSend } from "./BenchSend";

const body = { bench: "fx-sma-1", years: 4, digest: "ff48080bce692037", bars_per_second: 5_000_000, cpu: "Test CPU", ssd_model: "Test SSD", ssd_gb: 512, machine: "ab".repeat(32) };
const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
afterEach(() => vi.unstubAllGlobals());

function serve(routes: Record<string, (init?: RequestInit) => Response>) {
  const calls: { method: string; url: string; body?: unknown }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    calls.push({ method, url, body: init?.body ? JSON.parse(String(init.body)) : undefined });
    const route = routes[`${method} ${url}`];
    return route ? route(init) : json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  return calls;
}

test("nothing is asked of the Service before the person opens the send; the body is shown as it is and goes only on the press", async () => {
  let sent: { id: string; problem: string; official: boolean; digest: string; sent_at: string }[] = [];
  const calls = serve({
    "GET /api/bench/outgoing": () => json({ body, seen: "s1", to: "https://quantsdig.com/api/bench/v1/results", sent }),
    "POST /api/bench/send": () => { sent = [{ id: "r1", problem: "fx-sma-1/4y", official: true, digest: body.digest, sent_at: "2026-12-16T10:00:00Z" }]; return json(sent[0]); },
    "POST /api/bench/withdraw": () => { sent = []; return json({ withdrawn: "r1" }); },
  });
  render(<BenchSend runs={[{ bench: "fx-sma-1", name: "1通り", digest: body.digest }]} />);
  expect(calls).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "順位のページに送る…" }));
  const shown = await screen.findByLabelText("送る中身");
  expect(JSON.parse(shown.textContent!)).toEqual(body);
  expect(screen.getByRole("dialog")).toHaveTextContent("シリアル番号は送りません");
  expect(screen.getByRole("dialog")).toHaveTextContent("確かめているのは、答えが正しいことと、数字どうしが合うことだけです");
  expect(calls.filter(c => c.method === "POST")).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "この内容で送る" }));
  expect(await screen.findByText(/送りました/)).toBeInTheDocument();
  expect(calls.find(c => c.method === "POST")).toEqual({ method: "POST", url: "/api/bench/send", body: { digest: body.digest, seen: "s1", human_confirmed: true } });
  expect(screen.getAllByRole("link", { name: /順位のページ/ })[0]).toHaveAttribute("href", "https://quantsdig.com/bench/");
  // The sent one is listed and can be withdrawn.
  const list = await screen.findByRole("region", { name: "この PC から送った結果" });
  fireEvent.click(within(list).getByRole("button", { name: "取り消す" }));
  await waitFor(() => expect(screen.queryByRole("region", { name: "この PC から送った結果" })).toBeNull());
  expect(calls.at(-2)).toEqual({ method: "POST", url: "/api/bench/withdraw", body: { id: "r1", human_confirmed: true } });
});

test("a result not better than the one sent before says the board does not change, and the board's refusals are told in words", async () => {
  let answer = () => json({ id: "r1", problem: "fx-sma-1/4y", official: true, improved: false, best_bars_per_second: 6_000_000 });
  serve({
    "GET /api/bench/outgoing": () => json({ body, to: "https://quantsdig.com/api/bench/v1/results", sent: [] }),
    "POST /api/bench/send": () => answer(),
  });
  const { unmount } = render(<BenchSend runs={[{ bench: "fx-sma-1", name: "1通り", digest: body.digest }]} />);
  fireEvent.click(screen.getByRole("button", { name: "順位のページに送る…" }));
  fireEvent.click(await screen.findByRole("button", { name: "この内容で送る" }));
  expect(await screen.findByText(/600万 本\/秒）の方が速いので、順位は変わりません/)).toBeInTheDocument();
  unmount();
  answer = () => json({ error: { code: "RATE_LIMITED", message: "20 a day" } }, 429);
  render(<BenchSend runs={[{ bench: "fx-sma-1", name: "1通り", digest: body.digest }]} />);
  fireEvent.click(screen.getByRole("button", { name: "順位のページに送る…" }));
  fireEvent.click(await screen.findByRole("button", { name: "この内容で送る" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("1日の回数の上限");
});

test("forgetting this machine's ID asks first, then withdraws everything", async () => {
  const calls = serve({
    "GET /api/bench/outgoing": () => json({ body, to: "https://quantsdig.com/api/bench/v1/results", sent: [] }),
    "POST /api/bench/forget": () => json({ forgotten: true, deleted: 2 }),
  });
  render(<BenchSend runs={[{ bench: "fx-sma-1", name: "1通り", digest: body.digest }]} />);
  fireEvent.click(screen.getByRole("button", { name: "順位のページに送る…" }));
  fireEvent.click(await screen.findByRole("button", { name: "この PC の識別を消す…" }));
  expect(calls.some(c => c.url === "/api/bench/forget")).toBe(false);
  fireEvent.click(within(screen.getByRole("group", { name: "この PC の識別を消す" })).getByRole("button", { name: "消す" }));
  expect(await screen.findByText(/取り消した結果 2 件/)).toBeInTheDocument();
  expect(calls.at(-1)).toEqual({ method: "POST", url: "/api/bench/forget", body: { human_confirmed: true } });
});

test("the runs of every bench are shown each as it is, and one press sends them one bench after another, naming the bench", async () => {
  // Decided 2026-12-19: send all of them, and show them per bench; fx-sma-1 unnamed, the others named, sent apart.
  const tick = { bench: "fx-tick-1", years: 3, digest: "t1", median_ms: 2.5, cpu: "Test CPU", machine: "ab".repeat(32) };
  const calls = serve({
    "GET /api/bench/outgoing": () => json({ body, seen: "s1", to: "https://quantsdig.com/api/bench/v1/results", sent: [] }),
    "GET /api/bench/outgoing?bench=fx-tick-1": () => json({ body: tick, seen: "s2", to: "https://quantsdig.com/api/bench/v1/results", sent: [] }),
    "POST /api/bench/send": init => { const b = JSON.parse(String(init!.body)) as { bench?: string }; return json({ id: b.bench ?? "fx-sma-1", problem: `${b.bench ?? "fx-sma-1"}/3y`, official: true }); },
  });
  render(<BenchSend runs={[{ bench: "fx-tick-1", name: "ティックから合図まで", digest: "t1" }, { bench: "fx-sma-1", name: "1通り", digest: body.digest }]} />);
  fireEvent.click(screen.getByRole("button", { name: "順位のページに送る…" }));
  const shown = await screen.findByRole("region", { name: "ティックから合図までの送る中身" });
  expect(JSON.parse(within(shown).getByLabelText("送る中身").textContent!)).toEqual(tick);
  expect(JSON.parse(within(screen.getByRole("region", { name: "1通りの送る中身" })).getByLabelText("送る中身").textContent!)).toEqual(body);
  fireEvent.click(screen.getByRole("button", { name: "この内容で送る（2件）" }));
  expect(await screen.findByText(/送りました（fx-sma-1\/3y）/)).toBeInTheDocument();
  expect(calls.filter(c => c.method === "POST").map(c => c.body)).toEqual([
    { bench: "fx-tick-1", digest: "t1", seen: "s2", human_confirmed: true },
    { digest: body.digest, seen: "s1", human_confirmed: true },
  ]);
  expect(screen.getByText(/送りました（fx-tick-1\/3y）/)).toBeInTheDocument();
});
