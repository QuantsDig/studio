import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Providers, { providerCounts } from "./Providers";
import { connectionView, lacking } from "./providerLabels";
import { provider, serveProviders } from "./providerFixtures";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });

it("lists approval and connection as two columns, and says nothing is started while not approved", async () => {
  const { fetch } = serveProviders([
    provider(),
    provider({ name: "kabu", approval: "UNAPPROVED", connection: { state: "DISABLED", since: "2026-11-21T01:00:00Z" }, values: {} }),
    provider({ name: "moo", approval: "CHANGED", connection: { state: "DISABLED", since: "2026-11-21T01:00:00Z" }, values: {} }),
  ]);
  vi.stubGlobal("fetch", fetch);
  render(<Providers />);
  const row = (await screen.findByRole("rowheader", { name: /^ibkr/ })).closest("tr")!;
  expect(within(row).getByText("承認済み")).toBeInTheDocument();
  expect(within(row).getByText("接続中")).toBeInTheDocument();
  expect(within(row).getByText(/ポート 4002/)).toBeInTheDocument();
  const kabu = screen.getByRole("rowheader", { name: /^kabu/ }).closest("tr")!;
  expect(within(kabu).getByText("未承認")).toBeInTheDocument();
  expect(within(kabu).getAllByText("—").length).toBeGreaterThan(0);
  const moo = screen.getByRole("rowheader", { name: /^moo/ }).closest("tr")!;
  expect(within(moo).getByText("内容が変わりました")).toBeInTheDocument();
});

it("says an approval carried over from the version before, in the list and in the detail", async () => {
  vi.stubGlobal("fetch", serveProviders([
    provider({ name: "gmo-fx", version: "0.6.2", approval_carried: { from_version: "0.6.1", at: "2026-12-01T03:00:00Z" } }),
    provider({ name: "kabu", approval: "UNAPPROVED", approval_carried: null, values: {} }),
  ]).fetch);
  render(<Providers />);
  const row = (await screen.findByRole("rowheader", { name: /^gmo-fx/ })).closest("tr")!;
  expect(within(row).getByText("版 0.6.1の承認を引き継ぎ", { exact: false })).toBeInTheDocument();
  expect(screen.getByRole("rowheader", { name: /^kabu/ }).closest("tr")!.textContent).not.toContain("引き継ぎ");
  fireEvent.click(screen.getByRole("button", { name: "詳しく（gmo-fx）" }));
  expect(await screen.findByText(/版 0.6.1の承認を引き継ぎ（2026/)).toBeInTheDocument();
});

it("says the connection in its own words and a reason code it does not know as it is", () => {
  const p = (state: string, extra = {}) => connectionView(provider({ connection: { state, since: "2026-11-21T01:00:00Z", ...extra } as never }));
  expect(p("CONNECTING").text).toBe("接続を試みています");
  expect(p("RECONNECTING").text).toBe("再接続中");
  expect(p("FAILED", { reason: { code: "CONNECT", message: "x" } })).toMatchObject({ text: "切断", attention: true });
  expect(p("ATTENTION", { reason: { code: "AUTH_REQUIRED", message: "" }, needs_human: true })).toMatchObject({ text: "要確認: ログインが必要です", note: "ゲートウェイの画面で操作してください" });
  // A provider that takes an API key (gmo-coin 0.3, 旧番号 1625; gmo-fx) is asked for the key again, not a gateway's screen.
  const keyed = connectionView(provider({ name: "gmo-coin", params: [{ name: "api_key", label: "API キー", kind: "secret", required: false, default: null }],
    connection: { state: "ATTENTION", since: "2026-11-21T01:00:00Z", reason: { code: "AUTH_REQUIRED", message: "" }, needs_human: true } as never }));
  expect(keyed).toMatchObject({ text: "要確認: API キーが無いか、受け付けられませんでした", note: "データ設定のこのプロバイダーの欄で、API キーと API シークレットを入れ直してください" });
  expect(keyed.note).not.toContain("ゲートウェイ");
  // 旧番号 2171: no settings at all and an outside host (gmo-coin's public market data): no key to enter and no gateway to log in to.
  const free = connectionView(provider({ name: "gmo-coin", params: [], hosts: ["api.coin.z.com"],
    connection: { state: "ATTENTION", since: "2026-11-21T01:00:00Z", reason: { code: "AUTH_REQUIRED", message: "" }, needs_human: true } as never }));
  expect(free.text).toBe("要確認: 相手が認証を求めました（このプロバイダーに入れるキーはありません）");
  expect(free.note).toBeUndefined();
  // gmo-fx 0.7.1: the keys are optional (the market needs none), so an AUTH_REQUIRED is the account's or an order's, not the connection's.
  const optionalKeys = connectionView(provider({ name: "gmo-fx", params: [
    { name: "api_key", label: "API キー", kind: "secret", required: false, optional: true, default: null },
    { name: "api_secret", label: "API シークレット", kind: "secret", required: false, optional: true, default: null }],
    connection: { state: "ATTENTION", since: "2026-11-21T01:00:00Z", reason: { code: "AUTH_REQUIRED", message: "" }, needs_human: true } as never }));
  expect(optionalKeys.text).toBe("要確認: 口座や注文の呼びに、API キーが無いか、受け付けられませんでした（相場にはキーは要りません）");
  expect(optionalKeys.note).toContain("相場だけなら要りません");
  expect(optionalKeys.note).not.toContain("ゲートウェイ");
  expect(p("ATTENTION", { reason: { code: "X_WEIRD", message: "" }, retryable: true })).toMatchObject({ text: "要確認: X_WEIRD", note: "自動で再試行します" });
  expect(p("READY", { layers: { "1": { up: false, planned: true } } }).text).toBe("予定された切れ目");
  expect(connectionView(provider({ connection: { state: "DISABLED", since: "t", reason: { code: "PARAM_REQUIRED", message: "" } } })).note).toBe("接続先の設定が足りません");
  expect(providerCounts([provider(), provider({ name: "b", approval: "UNAPPROVED" })])).toMatchObject({ total: 2, approved: 1, unapproved: 1, up: 1 });
});

it("approves only after reading the command and ticking, with the fingerprint it showed", async () => {
  let approved = false;
  const unapproved = provider({
    name: "mock", approval: "UNAPPROVED", approved_fingerprint: null, launch: { mode: "spawn", command: ["python3", "mock.py", "{port}"] },
    connection: { state: "DISABLED", since: "t" }, values: {},
  });
  const { fetch, calls } = serveProviders([unapproved], {
    "GET /api/providers": () => [200, { providers: [approved ? { ...unapproved, approval: "APPROVED", approved_fingerprint: unapproved.fingerprint } : unapproved] }],
    "POST /api/providers/mock/approve": () => { approved = true; return [200, { ...unapproved, approval: "APPROVED", approved_fingerprint: unapproved.fingerprint }]; },
  });
  vi.stubGlobal("fetch", fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（mock）" }));
  expect(screen.getByLabelText("起動コマンド")).toHaveTextContent("python3 mock.py {port}");
  fireEvent.click(screen.getByRole("button", { name: "読んで承認する" }));
  const go = screen.getByRole("button", { name: "承認する" });
  expect(go).toBeDisabled();
  expect(screen.getByLabelText("起動コマンド（承認する内容）")).toHaveTextContent("python3 mock.py {port}");
  expect(screen.getByText(unapproved.fingerprint)).toBeInTheDocument();
  fireEvent.click(screen.getByLabelText("このコマンドを、この指紋のままで起動することを許します"));
  fireEvent.click(go);
  expect(await screen.findByText(/承認しました（指紋 abababababab…）/)).toBeInTheDocument();
  expect(calls.find(c => c.url.endsWith("/approve"))!.body).toEqual({ fingerprint: unapproved.fingerprint, human_confirmed: true });
});

it("shows the old and new fingerprint when the file changed, and the declared address of an attached provider", async () => {
  const changed = provider({ approval: "CHANGED", approved_fingerprint: "11".repeat(32), connection: { state: "DISABLED", since: "t" } });
  vi.stubGlobal("fetch", serveProviders([changed]).fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（ibkr）" }));
  expect(screen.getByRole("note")).toHaveTextContent("内容が変わりました。もう一度読んで承認してください。");
  expect(screen.getByLabelText("接続先の宛先")).toHaveTextContent("同じPCの run/ibkr.sock");
  fireEvent.click(screen.getByRole("button", { name: "読んで承認する" }));
  expect(screen.getByText(/前に承認した指紋/)).toHaveTextContent("1111");
  expect(screen.getByText(/QuantsDigはここに接続しに行きます（QuantsDigは起動しません）/)).toBeInTheDocument();
  expect(screen.getByLabelText("この宛先に、この指紋のままで接続することを許します")).toBeInTheDocument();
});

it("saves the target, shows the field the Service refused, and checks only on its own button", async () => {
  const p = provider();
  const { fetch, calls } = serveProviders([p], {
    "POST /api/providers/ibkr/settings": body => (body.values as Record<string, string>).port === "99999"
      ? [400, { error: { code: "PROVIDER_PARAM_INVALID", message: "bad", details: { param: "port", message: "1〜65535 の整数を入れてください" } } }]
      : [200, { ...p, values: body.values }],
    "POST /api/providers/ibkr/check": () => [200, { ...p, last_check: { at: "2026-11-21T01:02:03Z", ok: true, steps: [{ name: "ping", ok: true, ms: 12 }, { name: "spec", ok: true, ms: 30 }] } }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（ibkr）" }));
  expect(screen.getByText("ログインは、ゲートウェイ（IB Gateway など）の画面で行います。QuantsDigにはパスワードを入れません。")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText("ポート"), { target: { value: "99999" } });
  expect(screen.getByText("保存してから確認します")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  expect(await screen.findByText("1〜65535 の整数を入れてください")).toBeInTheDocument();
  expect(calls.some(c => c.url.endsWith("/check"))).toBe(false);
  fireEvent.change(screen.getByLabelText("ポート"), { target: { value: "4001" } });
  fireEvent.click(screen.getByRole("button", { name: "接続確認" }));
  expect(await screen.findByText(/に確認 ・ 応答 12ミリ秒 ・ hello 成功 ・ spec を取得/)).toBeInTheDocument();
  expect(calls.map(c => c.url).filter(u => u.includes("ibkr/"))).toEqual(["/api/providers/ibkr/settings", "/api/providers/ibkr/settings", "/api/providers/ibkr/check"]);
});

it("reports a failed check as a fact, with what the provider wrote", async () => {
  const p = provider({ launch: { mode: "spawn", command: ["x"] }, last_check: {
    at: "2026-11-21T01:02:03Z", ok: false, steps: [{ name: "open", ok: false, ms: 5, detail: "No such file" }], stderr_head: ["boom"],
  } });
  vi.stubGlobal("fetch", serveProviders([p]).fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（ibkr）" }));
  expect(screen.getByText(/起動できませんでした: No such file/)).toBeInTheDocument();
  fireEvent.click(screen.getByText("プロバイダーが書いたもの"));
  expect(screen.getByText("boom")).toBeInTheDocument();
});

it("reads the list again every five seconds and marks what a rescan found, without starting anything", async () => {
  vi.useFakeTimers();
  let list = [provider()];
  const { fetch, calls } = serveProviders([], {
    "GET /api/providers": () => [200, { providers: list }],
    "POST /api/providers/rescan": () => [200, { providers: [...list, provider({ name: "new1", approval: "UNAPPROVED", connection: { state: "DISABLED", since: "t" } })], found_new: ["new1"] }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<Providers />);
  await act(async () => { await vi.advanceTimersByTimeAsync(10); });
  expect(screen.getByText("接続中")).toBeInTheDocument();
  list = [provider({ connection: { state: "RECONNECTING", since: "2026-11-21T01:10:00Z" } })];
  await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
  expect(screen.getByText("再接続中")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "再読み込み" }));
  await act(async () => { await vi.advanceTimersByTimeAsync(10); });
  expect(screen.getByRole("status")).toHaveTextContent("1件見つかりました（new1）");
  expect(calls.filter(c => c.method === "POST").map(c => c.url)).toEqual(["/api/providers/rescan"]);
});

it("lists the provider.json that could not be read", async () => {
  vi.stubGlobal("fetch", serveProviders([], { "GET /api/providers": () => [200, { providers: [], issues: [{ message: "unknown field" }] }] }).fetch);
  render(<Providers />);
  expect(await screen.findByText("置かれたプロバイダーはまだありません。")).toBeInTheDocument();
  expect(screen.getByText(/読み込めなかった provider.json が 1 件/)).toBeInTheDocument();
  await waitFor(() => expect(screen.getByText("unknown field")).toBeInTheDocument());
});

const HASH = "ab".repeat(32);
const plan = {
  install: [
    { kind: "files" as const, from: "src", to: "." },
    { kind: "venv" as const, python: "3.11", index: "https://pypi.org/simple", packages: [
      { name: "ibapi-free", version: "10.19", sha256: [HASH], size_bytes: 2_500_000 },
      { name: "protobuf", version: "5.1", sha256: [HASH], size_bytes: null, source: true },
    ] },
    { kind: "check" as const },
  ],
  auto_start: { command: ["{venv}/bin/python", "{app}/p.py"], wait_s: 5 },
};

it("shows what the approval allows: the things fetched with their hashes, where they go, and the start command", async () => {
  const p = provider({ approval: "UNAPPROVED", approved_fingerprint: null, plan, prepared: false, connection: { state: "DISABLED", since: "t" }, values: {} });
  vi.stubGlobal("fetch", serveProviders([p]).fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（ibkr）" }));
  fireEvent.click(screen.getByRole("button", { name: "読んで承認する" }));
  const shown = screen.getByRole("group", { name: "準備と起動（承認が許すこと）" });
  expect(shown).toHaveTextContent("providers/ibkr/app/.");
  expect(shown).toHaveTextContent("providers/ibkr/venv/");
  expect(shown).toHaveTextContent("https://pypi.org/simple");
  const table = within(shown).getByRole("region", { name: "取得する物" });
  expect(within(table).getByText("ibapi-free")).toBeInTheDocument();
  expect(table).toHaveTextContent("2.4 MB");
  expect(table).toHaveTextContent("不明（取得時に分かる）");
  expect(table).toHaveTextContent("abababababab…");
  // A thing built here from its source says so, and the line says whose build steps run on this PC.
  expect(within(table).getByText("ソースからビルド").closest("td")).toHaveTextContent("protobuf");
  expect(within(shown).getByRole("note")).toHaveTextContent("配布元のビルド手順（setup.py）がこのPCで走ります（中身はsha256で固定）");
  expect(shown).toHaveTextContent("読み取りの適合検査を流す（書き込みは流しません）");
  expect(within(shown).getByLabelText("起動コマンド（準備と起動）")).toHaveTextContent("{venv}/bin/python {app}/p.py");
  // The tick names what is allowed: the preparation and the start, not only the connection.
  expect(screen.getByRole("button", { name: "承認する" })).toBeDisabled();
  fireEvent.click(screen.getByLabelText("上の準備（取得と置く場所）と起動を、この指紋のままで行うことを許します"));
  expect(screen.getByRole("button", { name: "承認する" })).toBeEnabled();
});

it("says what is still lacking, prepares, then starts, and lists each item the doctor found", async () => {
  let item = provider({ plan, prepared: false, install: null, connection: { state: "DISABLED", since: "t", reason: { code: "NOT_PREPARED", message: "準備(install)が済んでいません" } } });
  const { fetch, calls } = serveProviders([item], {
    "GET /api/providers": () => [200, { providers: [item] }],
    "POST /api/providers/ibkr/install": () => { item = { ...item, prepared: true, install: { declaration: item.fingerprint, at: "t", steps: [{ kind: "files", ok: true, detail: "" }] }, connection: { state: "DISABLED", since: "t" } }; return [200, item]; },
    "POST /api/providers/ibkr/start": () => { item = { ...item, connection: { state: "ATTENTION", since: "t", needs_human: true, reason: { code: "AUTH_REQUIRED", message: "login to IB Gateway" } } }; return [200, item]; },
    "POST /api/providers/ibkr/stop": () => { item = { ...item, connection: { state: "STOPPED", since: "t" } }; return [200, item]; },
    "POST /api/providers/ibkr/doctor": () => [200, { name: "ibkr", at: "2026-11-21T01:00:00Z", items: [
      { item: "承認", result: "found", fact: "承認済みです" }, { item: "ソケット", result: "missing", fact: "run/ibkr.sock がありません(プロバイダが起動していません)" },
      { item: "宣言(spec)", result: "unknown", fact: "まだつながっていないので分かりません" }] }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（ibkr）" }));
  expect(screen.getByText("あと足りないもの: 準備（取得と置く場所）が済んでいません。")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "始める" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "準備する" }));
  expect(await screen.findByText("あと足りないもの: まだ接続していません。「始める」で接続します。")).toBeInTheDocument();
  expect(calls.find(c => c.url.endsWith("/install"))!.body).toEqual({ human_confirmed: true });
  await waitFor(() => expect(screen.queryByRole("button", { name: "準備する" })).toBeNull());
  fireEvent.click(await screen.findByRole("button", { name: "始める" }));
  expect(await screen.findByText(/人の操作が要ります（ログインが必要です）。プロバイダーの言葉: login to IB Gateway/)).toBeInTheDocument();
  expect(calls.find(c => c.url.endsWith("/start"))!.body).toEqual({ human_confirmed: true });
  fireEvent.click(await screen.findByRole("button", { name: "接続を止める" }));
  expect(await screen.findByText("あと足りないもの: 止めています。「始める」で接続します。")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "状態を調べる" }));
  const result = await screen.findByRole("list", { name: "調べた結果" });
  expect(within(result).getAllByRole("listitem").map(li => li.textContent)).toEqual([
    "見つかった 承認: 承認済みです", "見つからない ソケット: run/ibkr.sock がありません(プロバイダが起動していません)", "分からない 宣言(spec): まだつながっていないので分かりません",
  ]);
});

it("shows a refused step as a fact, and names the first thing lacking in the order the person does it", async () => {
  expect(lacking(provider({ approval: "UNAPPROVED" }))).toBe("承認が済んでいません。");
  expect(lacking(provider({ missing_params: ["port"] }))).toBe("接続先の設定が足りません: ポート。");
  expect(lacking(provider({ plan, prepared: false, install: { declaration: "x", at: "t", steps: [{ kind: "venv", ok: false, detail: "no network" }] } })))
    .toBe("準備の venv の手順が失敗しました: no network");
  expect(lacking(provider())).toBeUndefined();
  expect(lacking(provider({ prepared: null }))).toBeUndefined();
  // Connected, with the gateway's link to the broker down: which link, why, and that a person acts in the gateway.
  const cut = provider({ connection: { state: "READY", since: "t", layers: { "1": { up: true }, "2": { up: true }, "3": { up: false, reason: "LOGIN_EXPIRED", needs_human: true } } } });
  expect(lacking(cut)).toBe("ゲートウェイと証券会社の間が切れています（LOGIN_EXPIRED）。ゲートウェイの画面でログインなどの操作が要ります。操作が済むと、そのまま戻ります。");
  expect(connectionView(cut)).toMatchObject({ text: "一部が切れています", note: "ゲートウェイと証券会社の間が切れています", attention: true });
  const p = provider({ approval: "APPROVED", plan, prepared: false });
  vi.stubGlobal("fetch", serveProviders([p], { "POST /api/providers/ibkr/install": () => [409, { error: { code: "PROVIDER_NOT_APPROVED", message: "承認が済んでいません" } }] }).fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（ibkr）" }));
  fireEvent.click(screen.getByRole("button", { name: "準備する" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("承認が済んでいません");
});

it("types a secret hidden, never fills it back, and keeps, replaces or deletes it as asked", async () => {
  const params = [
    { name: "key", label: "APIキー", kind: "secret" as const, required: true },
    { name: "note", label: "合言葉", kind: "secret" as const, required: false },
  ];
  const p = { ...provider(), params, values: {}, secrets: { key: false, note: true } };
  const { fetch, calls } = serveProviders([p], {
    "POST /api/providers/ibkr/settings": body => {
      const v = body.values as Record<string, string | null>;
      return [200, { ...p, secrets: { key: "key" in v ? v.key !== null : true, note: "note" in v ? v.note !== null : true } }];
    },
  });
  vi.stubGlobal("fetch", fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（ibkr）" }));
  const key = screen.getByLabelText(/APIキー/) as HTMLInputElement;
  expect(key.type).toBe("password");
  expect(key.value).toBe("");
  expect(screen.getByText("入っていません")).toBeInTheDocument();
  expect(screen.getByText("入っています")).toBeInTheDocument();
  expect(screen.getByText("APIキーなどの伏せた欄は、このPCにだけ置きます。入れた値は画面に戻しません。")).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: "消す" })).toHaveLength(1);
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();

  fireEvent.change(key, { target: { value: " abc " } });
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(screen.queryByText("入っていません")).not.toBeInTheDocument());
  expect((screen.getByLabelText(/APIキー/) as HTMLInputElement).value).toBe("");
  expect(screen.getByText("保存しました。この値でつなぎ直しています（再起動は要りません）。")).toBeInTheDocument();
  const saves = () => calls.filter(c => c.url.endsWith("/settings")).map(c => (c.body as { values: unknown }).values);
  expect(saves()).toEqual([{ key: "abc" }]);

  fireEvent.click(screen.getByRole("button", { name: "消す" }));
  expect(screen.getByText("保存すると消します")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(saves()).toHaveLength(2));
  expect(saves()[1]).toEqual({ note: null });
});

it("shows the conditions of a currency history, fetches only after the tick, and repeats from where each batch reached", async () => {
  const p = provider({ name: "gmo-fx", spec: { capabilities: ["market.history"], markets: ["FX"] } });
  const conditions = ["GMOコインでの取引のための研究・バックテストに限る", "本人以外に表示・共有・配布しない"];
  let confirmed = false;
  let batch = 0;
  const { fetch, calls } = serveProviders([p], {
    "POST /api/providers/gmo-fx/history": body => {
      if (!body.id) return [200, { datasets: [{ market: "FX", id: "gmo-klines", class: "FX", symbols: ["EUR_JPY", "USD_JPY"], relation: "fx_bar_m1",
        storable: { value: "CONDITIONAL", conditions }, granularity: { MIN1: { from: "2023-10-28T00:00:00Z" } } }] }];
      if (!body.fetch) return [200, { relation: "fx_bar_m1", from: body.from, to: "2026-11-26T23:00:00Z", calls: 30, seconds: 30,
        storable: { value: "CONDITIONAL", conditions }, stored_through: null, terms_confirmed: confirmed }];
      if (body.terms_confirmed) confirmed = true;
      batch += 1;
      return [200, { calls: 20, rows: 1000, view: batch, through: batch === 1 ? "2026-11-15T00:00:00Z" : "2026-11-26T23:00:00Z", done: batch === 2 }];
    },
  });
  vi.stubGlobal("fetch", fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（gmo-fx）" }));
  const terms = await screen.findByRole("group", { name: "保存の条件" });
  expect(within(terms).getByText(conditions[0])).toBeInTheDocument();
  expect((screen.getByLabelText("通貨ペア") as HTMLSelectElement).value).toBe("USD_JPY");
  expect(screen.getByText(/要求 30 回・およそ 30秒/)).toBeInTheDocument();
  const go = screen.getByRole("button", { name: "条件を確かめて取り込む" });
  expect(go).toBeDisabled();
  fireEvent.click(within(terms).getByLabelText("この条件で使います"));
  fireEvent.click(go);
  expect(await screen.findByText(/まで取り込みました（2,000 行）/)).toBeInTheDocument();
  const fetches = calls.filter(c => c.body?.fetch).map(c => c.body!);
  expect(fetches).toHaveLength(2);
  expect(fetches[0]).toMatchObject({ symbol: "USD_JPY", human_confirmed: true, terms_confirmed: true });
  expect(fetches[1].from).toBe("2026-11-15T00:00:00Z");
  expect(await screen.findByText(/このペアで確かめ済みです/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "取り込む" })).toBeEnabled();
});

it("shows no currency history for a provider that is not connected", async () => {
  const p = provider({ name: "gmo-fx", spec: { capabilities: [], markets: ["FX"] }, connection: { state: "CONNECTING", since: "2026-11-21T01:00:00Z" } });
  const { fetch, calls } = serveProviders([p]);
  vi.stubGlobal("fetch", fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（gmo-fx）" }));
  expect(screen.queryByRole("group", { name: "為替の履歴" })).not.toBeInTheDocument();
  expect(calls.some(c => c.url.endsWith("/history"))).toBe(false);
});

it("shows the hosts a declaration says it talks to as its writer's word, and says so when none are written", async () => {
  const facts = async (hosts: string[] | null | undefined) => {
    const item = provider({ name: "mock", hosts });
    vi.stubGlobal("fetch", serveProviders([item], {}).fetch);
    const view = render(<Providers />);
    fireEvent.click(await screen.findByRole("button", { name: "詳しく（mock）" }));
    const line = screen.getByText(/通信する相手/);
    expect(line).toHaveTextContent("通信を制限していません");
    const text = line.textContent ?? "";
    view.unmount();
    return text;
  };
  expect(await facts(["api.example.com", "ws.example.com"])).toMatch(/: api\.example\.com・ws\.example\.com$/);
  expect(await facts([])).toMatch(/外へは出ない、と書かれています$/);
  expect(await facts(null)).toMatch(/書かれていません$/);
  expect(await facts(undefined)).toMatch(/書かれていません$/);
});

it("marks a provider of invented values as synthetic, in the list and in the detail", async () => {
  vi.stubGlobal("fetch", serveProviders([provider({ name: "synth-fx", synthetic: true }), provider({ name: "gmo-fx" })]).fetch);
  render(<Providers />);
  const row = (await screen.findByRole("rowheader", { name: /^synth-fx/ })).closest("tr")!;
  expect(within(row).getByText("（合成）")).toBeInTheDocument();
  expect(screen.getByRole("rowheader", { name: /^gmo-fx/ }).textContent).not.toContain("合成");
  fireEvent.click(screen.getByRole("button", { name: "詳しく（synth-fx）" }));
  expect(await screen.findByRole("heading", { name: /synth-fx（合成）/ })).toBeInTheDocument();
});

/** 旧番号 2171: the conditions the declaration states (what it needs, including how the data may be used) and its hosts are on the page where the approval is confirmed. */
it("shows the declared conditions and hosts where the approval is confirmed", async () => {
  const coin = provider({ name: "gmo-coin", approval: "UNAPPROVED", launch: { mode: "spawn", command: ["qrp-provider-gmo-coin"] }, params: [], values: {},
    needs: ["API キーは要らない", "取った値は GMOコインでの取引のための研究にだけ使い、本人以外に見せない"], hosts: ["api.coin.z.com"], spec: null });
  vi.stubGlobal("fetch", serveProviders([coin]).fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（gmo-coin）" }));
  fireEvent.click(screen.getByRole("button", { name: "読んで承認する" }));
  const group = screen.getByRole("group", { name: "宣言された条件（承認する内容）" });
  expect(group).toHaveTextContent("取った値は GMOコインでの取引のための研究にだけ使い、本人以外に見せない");
  expect(group).toHaveTextContent("api.coin.z.com");
});

/** 旧番号 2171: a provider with no settings that talks to an outside host says it needs no key, not that it has "no settings" as a gateway's would. */
it("says a provider with no settings that talks outside needs no key, only its approval", async () => {
  const coin = provider({ name: "gmo-coin", launch: { mode: "spawn", command: ["qrp-provider-gmo-coin"] }, needs: [], params: [], values: {},
    hosts: ["api.coin.z.com"], spec: { capabilities: ["events"], markets: ["CRYPTO"] } });
  vi.stubGlobal("fetch", serveProviders([coin]).fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（gmo-coin）" }));
  expect(screen.getByText(/このプロバイダーは、キーも接続先の設定も要りません。承認すると使えます/)).toBeInTheDocument();
  expect(screen.queryByText("このプロバイダーは、接続先の設定を持ちません。")).toBeNull();
});

/** 2026-12-22, the first look at gmo-coin on a handed-out build: a provider of public market data has no login and no account to try. */
it("says nothing of a gateway login or a paper account for a provider of market data alone with nothing to set", async () => {
  const coin = provider({ name: "gmo-coin", launch: { mode: "spawn", command: ["qrp-provider-gmo-coin"] }, needs: [], params: [], values: {},
    spec: { capabilities: ["events"], markets: ["CRYPTO"] } });
  vi.stubGlobal("fetch", serveProviders([coin]).fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（gmo-coin）" }));
  expect(screen.getByText("このプロバイダーは、接続先の設定を持ちません。")).toBeInTheDocument();
  expect(screen.queryByText(/IB Gateway/)).toBeNull();
  expect(screen.queryByText(/実口座で確かめたか/)).toBeNull();
});

/** gmo-fx 0.7.1: the keys are optional. The page says the approval is enough for what needs no key, and the field is marked 任意, not 必須. */
it("says an optional key may be left out, and marks its field 任意", async () => {
  const fx = provider({ name: "gmo-fx", approval: "APPROVED", launch: { mode: "spawn", command: ["qrp-provider-gmo-fx"] }, values: {}, missing_params: [],
    params: [
      { name: "api_key", label: "GMOコイン 外国為替FX の API キー", kind: "secret", required: false, optional: true, default: null },
      { name: "api_secret", label: "GMOコイン 外国為替FX の API シークレット", kind: "secret", required: false, optional: true, default: null }],
    hosts: ["forex-api.coin.z.com"], spec: null });
  vi.stubGlobal("fetch", serveProviders([fx]).fetch);
  render(<Providers />);
  fireEvent.click(await screen.findByRole("button", { name: "詳しく（gmo-fx）" }));
  expect(await screen.findByText(/キーは任意です。入れなくても、承認すると使えます/)).toBeInTheDocument();
  expect(screen.getAllByPlaceholderText("任意")).toHaveLength(2);
  expect(screen.queryByPlaceholderText("必須")).toBeNull();
});
