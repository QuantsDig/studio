import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { forgetUpdates, ImportantNotice, UpdateBadge, UpdatesSection, whyText } from "./Updates";
import type { Updates } from "./api";

beforeEach(() => forgetUpdates());
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const base: Updates = {
  check: true, place: "https://updates.quantsdig.com/latest.json", sends: "この宛先に、接続元の IP アドレスと時刻が届きます。版・OS・口座・キー・Strategy は送りません",
  current: "2026.12.5", latest: { version: "2026.12.10", pub_date: "2026-12-10T00:00:00Z", notes: "直したこと\n二行目", download_page: "https://dl.quantsdig.com/" },
  newer: true, checked_at: "2026-12-05T00:00:00Z", error: null,
  announcements: [
    { id: "a1", date: "2026-12-08", text: "ふつうのお知らせ", level: "info", read: false },
    { id: "a2", date: "2026-12-09", text: "大事なお知らせ\n続き", level: "important", read: false },
  ],
};

function serve(first: Updates | number) {
  const calls: string[] = [];
  let now = typeof first === "number" ? undefined : first;
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    calls.push(`${method} ${url}${init?.body ? ` ${init.body}` : ""}`);
    if (!now) return new Response(JSON.stringify({ error: { code: "NOT_FOUND", message: "no such API" } }), { status: first as number });
    if (url === "/api/updates/settings") now = { ...now, check: JSON.parse(init!.body as string).check };
    const read = url.match(/^\/api\/updates\/announcements\/(.+)\/read$/);
    if (read) now = { ...now, announcements: now.announcements.map(a => a.id === read[1] ? { ...a, read: true } : a) };
    return new Response(JSON.stringify(now), { status: 200 });
  }));
  return calls;
}

it("tells how to install from the download page without naming an invitation", async () => {
  serve(base);
  const { container } = render(<UpdatesSection />);
  expect(await screen.findByRole("link", { name: "ダウンロードのページを開く" })).toHaveAttribute("href", "https://dl.quantsdig.com/");
  expect(container).toHaveTextContent("入れるときは、そのページから新しいインストーラを落として、動かします。");
  expect(container.textContent).not.toMatch(/招待|メールアドレス/);
});

it("shows a badge in the header only when a newer version is out", async () => {
  serve(base);
  render(<UpdateBadge />);
  expect(await screen.findByRole("link", { name: /新しい版 2026\.12\.10/ })).toHaveAttribute("href", "/setup#setup-update");
});

it("shows no badge when up to date, or where the check cannot be read", async () => {
  serve({ ...base, newer: false });
  const { container, unmount } = render(<UpdateBadge />);
  await waitFor(() => expect(fetch).toHaveBeenCalled());
  await act(async () => {});
  expect(container).toBeEmptyDOMElement();
  unmount(); forgetUpdates();
  serve(404);
  const other = render(<UpdateBadge />);
  await act(async () => {});
  expect(other.container).toBeEmptyDOMElement();
});

it("puts the newest important announcement not read above the page, and × marks it read", async () => {
  const calls = serve(base);
  render(<ImportantNotice />);
  const line = await screen.findByRole("status");
  expect(line).toHaveTextContent("お知らせ（2026-12-09）: 大事なお知らせ");
  expect(within(line).getByText(/^お知らせ/)).toHaveTextContent(/^お知らせ（2026-12-09）: 大事なお知らせ$/);
  fireEvent.click(within(line).getByRole("button", { name: "このお知らせを閉じる" }));
  await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
  expect(calls).toContain("POST /api/updates/announcements/a2/read {}");
});

it("says the state, the switch, what is sent and the announcements in the settings", async () => {
  const calls = serve(base);
  render(<UpdatesSection />);
  const section = await screen.findByRole("region", { name: "更新とお知らせ" });
  await within(section).findByText(/今の版 2026\.12\.5/);
  expect(section).toHaveTextContent("新しい版 2026.12.10 があります（2026-12-10 公開）。");
  expect(within(section).getByRole("link", { name: "ダウンロードのページを開く" })).toHaveAttribute("href", "https://dl.quantsdig.com/");
  expect(section).toHaveTextContent("お知らせ（2件、読んでいないもの 2件）");
  expect(section).toHaveTextContent("接続元の IP アドレスと時刻が届きます");
  fireEvent.click(within(section).getByLabelText("更新の確認（起動したときと、1日1回）"));
  await waitFor(() => expect(section).toHaveTextContent("更新の確認はオフです。"));
  expect(calls).toContain('PUT /api/updates/settings {"check":false}');
  expect(within(section).getByRole("button", { name: "今すぐ確かめる" })).toBeDisabled();
});

it("says a check that read nothing as a quiet line, not an alarm", async () => {
  serve({ ...base, newer: null, latest: null, error: "HTTP_404", announcements: [] });
  render(<UpdatesSection />);
  expect(await screen.findByText(/確かめられませんでした: 配る場所にまだ版が置かれていません/)).toHaveClass("muted");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(whyText("CONNECT")).toBe("配る場所につながりませんでした");
  expect(whyText("HTTP_503")).toBe("配る場所が 503 を返しました");
});

it("tells another device where the check is seen", async () => {
  serve(403);
  render(<UpdatesSection />);
  // jsdom's host is localhost: this machine.
  expect(await screen.findByText("更新の確認の状態を読めませんでした。")).toBeInTheDocument();
});

it("asks nothing on the public demo, which has no updates to tell (403, 旧番号 1583)", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  const calls = serve(base);
  setPublicDemo(true);
  try {
    render(<><UpdateBadge /><ImportantNotice /></>);
    await new Promise(done => setTimeout(done, 20));
    expect(calls).toEqual([]);
    expect(screen.queryByText("大事なお知らせ")).toBeNull();
  } finally { setPublicDemo(false); }
});
