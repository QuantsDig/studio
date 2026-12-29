// The frame of the screens in each language (旧番号 1449): the menu, the home, the notices, the made-up pair's panel, and what the tab's title says.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import App, { setupMissing, titleOf } from "./App";
import FxSyntheticPanel from "./FxSyntheticPanel";
import { HomeGuide } from "./HomeGuide";
import { LOCKED_SCREENS } from "./unlocks";
import { forgetShut } from "./shutFeatures";
import { setLang, t } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import type { Snapshot } from "./api";

afterEach(() => { cleanup(); forgetShut(); setLang("ja"); vi.unstubAllGlobals(); history.replaceState(null, "", "/"); localStorage.clear(); });

const snapshot = (over: Partial<Snapshot> = {}): Snapshot => ({
  demo: true,
  jquants: { credential: "MISSING", rate_limit_per_minute: null, rate_limit_error: null, connection: null, daily: { enabled: false }, daily_hour_jst: 19, daily_compute_hour_jst: 1, coverage: null },
  boj: { connection: null, coverage: null },
  settings: null,
  tasks: [],
  ...over,
});
const serve = (snap: Snapshot) => vi.stubGlobal("fetch", vi.fn(async (url: string) => new Response(JSON.stringify(url === "/api/providers" ? { providers: [] } : url === "/api/setup" ? snap : { error: { code: "NOT_FOUND", message: "x" } }), { status: url === "/api/providers" || url === "/api/setup" ? 200 : 404, headers: { "content-type": "application/json" } })));

it("shows the menu and the home in English, and in Japanese as before", async () => {
  setLang("en");
  serve(snapshot());
  const { container } = render(<App />);
  const nav = await screen.findByRole("navigation", { name: "Main navigation" });
  await waitFor(() => expect(Array.from(nav.querySelectorAll("a")).map(a => a.textContent)).not.toEqual([]));
  expect(Array.from(nav.querySelectorAll("a")).map(a => a.textContent)).toEqual(expect.arrayContaining(["Data settings", "Strategy", "Assumptions and rules", "Handbook", "Glossary", "Speed of this PC"]));
  expect(screen.getByRole("button", { name: "Menu" })).toBeInTheDocument();
  expect(await screen.findByText("Strategy list")).toBeInTheDocument();
  expect(screen.getByText("Write a definition, run a backtest and save it")).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "First 6 steps" })).toBeInTheDocument();
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("names the tab by the screen in the language of the screen, and keeps the terms in Japanese", () => {
  expect(titleOf("/setup")).toBe("データ設定 — Quants Dig Studio");
  setLang("en");
  expect(titleOf("/setup")).toBe("Data settings — Quants Dig Studio");
  expect(titleOf("/strategies/new")).toBe("New Strategy — Quants Dig Studio");
  expect(titleOf("/legal")).toBe("利用条件とデータの取り扱い — Quants Dig Studio");
  expect(LOCKED_SCREENS.map(s => t(s.name))).toEqual(["FX", "Crypto", "Accounts", "Indicators", "Deployments", "Report"]);
});

it("says what the data settings still lack, in each language", () => {
  const snap = snapshot({ demo: false });
  expect(setupMissing(snap)).toEqual(["日足をまだ取得していません", "買う候補にする銘柄の条件（いくらまでの銘柄を候補にするか）をまだ決めていません"]);
  setLang("en");
  expect(setupMissing(snap)).toEqual(["Daily bars have not been fetched yet", "The condition of the stocks to make purchase candidates (up to what price) has not been set yet"]);
});

it("shows the steps of the first use in English, with the counts of what is held", () => {
  setLang("en");
  const { container } = render(<HomeGuide snapshot={snapshot()} facts={{ strategies: 0, versions: 2, operations: undefined }} />);
  expect(container.textContent).toContain("Status: Saved Strategies: None yet.");
  expect(container.textContent).toContain("Saved versions: 2.");
  expect(container.textContent).toContain("Deployments: Could not be read.");
  expect(container.textContent).toContain("Running on synthetic data. Open the sample");
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("turns the made-up pair on and off with its words in English", async () => {
  setLang("en");
  const snap = snapshot({ demo: false, fx_synthetic: { on: false, pair: "DIG_JPY", shown_as: "DIG/JPY" } });
  const { container } = render(<FxSyntheticPanel snapshot={snap} changed={async () => {}} />);
  expect(screen.getByRole("region", { name: "Fictional pair" })).toHaveTextContent("Fictional pair DIG/JPY is not shown");
  fireEvent.click(screen.getByRole("button", { name: "Show DIG/JPY" }));
  expect(within(container).getByRole("button", { name: /Turning on…|Show DIG\/JPY/ })).toBeInTheDocument();
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});
