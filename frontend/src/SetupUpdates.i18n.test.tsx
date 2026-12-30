// The update check and notices, the data settings' line of the terms, the MCP settings and the notification settings (旧番号 2305): they read in both languages, and no key shows through.
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { forgetUpdates, ImportantNotice, UpdateBadge, UpdatesSection, whyText } from "./Updates";
import { LegalSection } from "./Legal";
import McpPanel from "./McpPanel";
import NotifyPanel, { LatestReport, notifyStateLabel, sentLabel } from "./Notify";
import type { Updates } from "./api";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
beforeEach(() => forgetUpdates());
afterEach(() => { cleanup(); setLang("ja"); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const texts = (root: HTMLElement) => [root.textContent ?? "", ...Array.from(root.querySelectorAll("[aria-label]")).map(e => e.getAttribute("aria-label") ?? "")].join("\n");
const clean = (text: string) => { expect(text).not.toMatch(written); expect(rawKeysIn(text)).toEqual([]); };

// `sends` and the notices' text come from the distribution site and the Service (their own words), so they are English here.
const base: Updates = {
  check: true, place: "https://updates.quantsdig.com/latest.json", sends: "The address receives the source IP address and the time",
  current: "2026.12.5", latest: { version: "2026.12.10", pub_date: "2026-12-10T00:00:00Z", notes: "Fixed things", download_page: "https://dl.quantsdig.com/" },
  newer: true, checked_at: "2026-12-05T00:00:00Z", error: null,
  announcements: [{ id: "a1", date: "2026-12-08", text: "An ordinary notice", level: "info", read: false }, { id: "a2", date: "2026-12-09", text: "An important notice\nmore", level: "important", read: false }],
};

it("keeps the Japanese words of the update section as they were", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json(base)));
  render(<UpdatesSection />);
  expect(await screen.findByText("新しい版 2026.12.10 があります（2026-12-10 公開）。")).toBeTruthy();
  expect(whyText("HTTP_500")).toBe("配る場所が 500 を返しました");
});

it("reads the badge, the notice, the update section and its reasons in English", async () => {
  setLang("en");
  vi.stubGlobal("fetch", vi.fn(async () => json(base)));
  const badge = render(<UpdateBadge />);
  expect(await screen.findByRole("link", { name: "New version 2026.12.10" })).toBeTruthy();
  badge.unmount(); forgetUpdates();
  const notice = render(<ImportantNotice />);
  await screen.findByText("Notice (2026-12-09): An important notice");
  expect(screen.getByRole("button", { name: "Close this notice" })).toBeTruthy();
  clean(texts(notice.container));
  notice.unmount(); forgetUpdates();
  const section = render(<UpdatesSection />);
  await screen.findByText("A new version 2026.12.10 is available (published 2026-12-10).");
  const text = texts(section.container);
  expect(text).toContain("Current version 2026.12.5 · Last checked");
  expect(text).toContain("Check for updates (at launch, and once a day)");
  expect(text).toContain("Open the download page");
  expect(text).toContain("To install it, download the new installer from that page and run it.");
  expect(text).not.toMatch(/invit|e-?mail address/i);
  expect(text).toContain("Notices (2, 2 unread)");
  expect(text).toContain("Important");
  expect(text).toContain("Mark as read");
  clean(text);
  for (const code of ["CONNECT", "BODY", "LATEST_MALFORMED", "HTTP_404", "HTTP_503"]) clean(whyText(code));
  section.unmount(); forgetUpdates();
  vi.stubGlobal("fetch", vi.fn(async () => json({ ...base, check: false })));
  const off = render(<UpdatesSection />);
  await screen.findByText("Checking for updates is off.");
  clean(texts(off.container));
});

it("reads the line of the terms in the data settings in English, the titles of the documents being the Service's own", async () => {
  setLang("en");
  vi.stubGlobal("fetch", vi.fn(async () => json({ needed: false, documents: [
    { id: "terms", title: "Terms", version: "2026-12-12", text: "", agreed: { version: "2026-12-12", at: "2026-12-09T00:00:00Z" } },
    { id: "privacy", title: "Privacy", version: "2026-12-12", text: "", agreed: null }] })));
  render(<LegalSection />);
  const section = screen.getByRole("region", { name: "Terms of use and data handling" });
  expect(await within(section).findByText("Terms version 2026-12-12 (agreed), Privacy version 2026-12-12")).toBeTruthy();
  expect(within(section).getByRole("link", { name: "Read the full text" })).toHaveAttribute("href", "/legal");
  clean(texts(section));
});

it("reads the MCP settings in English", async () => {
  setLang("en");
  vi.stubGlobal("fetch", vi.fn(async () => json({ command: "/usr/bin/quantsdig", args: ["mcp"], env: { QUANTSDIG_HOME: "/home/x" }, stable: false })));
  const { container } = render(<McpPanel />);
  await screen.findByText("Claude Desktop and others (JSON)");
  const text = texts(container);
  expect(text).toContain("Paste the following setting as it is into an AI app");
  expect(text).toContain("Copy (Codex and the ChatGPT desktop app (TOML))");
  expect(text).toContain("When the app is updated and the version changes, copy it again from here.");
  clean(text);
});

it("reads the notification settings and the latest report line in English", async () => {
  setLang("en");
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => String(url).includes("/reports/latest")
    ? json({ report: { day: "2026-12-05", created_at: "2026-12-05T10:00:00Z", text: "Report text", sent: { line: "SENT", mail: "FAILED" } } })
    : json({ line: "CONFIGURED", mail: "MISSING" })));
  const panel = render(<NotifyPanel changed={() => {}} />);
  await screen.findByText("LINE (Set up)");
  let text = texts(panel.container);
  expect(text).toContain("Email (Not set)");
  expect(text).toContain("Channel access token");
  expect(text).toContain("SMTP host");
  expect(text).toContain("Send a test (LINE)");
  clean(text);
  panel.unmount();
  const report = render(<LatestReport />);
  await screen.findByText(/Report of 2026-12-05/);
  text = texts(report.container);
  expect(text).toContain("LINE Sent · Email Could not send (FAILED)");
  clean(text);
  clean(notifyStateLabel("NOT_PRIVATE") + notifyStateLabel("LOCKED") + sentLabel("SENT"));
});
