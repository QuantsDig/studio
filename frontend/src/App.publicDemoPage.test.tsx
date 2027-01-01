import { render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

afterEach(() => { document.head.querySelectorAll('meta[name="qrp-public-demo"]').forEach(m => m.remove()); vi.unstubAllGlobals(); vi.resetModules(); });

it("makes none of the calls the public demo refuses when the page says it is the demo (旧番号 1583)", async () => {
  const meta = document.createElement("meta");
  meta.name = "qrp-public-demo"; meta.content = "1";
  document.head.appendChild(meta);
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    asked.push(String(url));
    const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    if (url === "/api/setup") return json({ demo: false, public_demo: true, data_kinds: { fx: true, jp_equity: false }, fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } });
    if (url === "/api/fx/pairs") return json({ pairs: [], max_bars: 5000, elapsed_ms: 1 });
    if (url === "/api/consent") return json({ accepted: true });
    return json({ error: { code: "PUBLIC_DEMO_NOT_ALLOWED", message: "公開デモでは呼べません" } }, 403);
  }));
  history.replaceState(null, "", "/");
  vi.resetModules();
  const { default: App } = await import("./App");
  render(<App />);
  expect(await screen.findByText(/^公開デモです。/)).toBeInTheDocument();
  // The first page says where the draft of an expression is kept (this browser only).
  expect(screen.getByText(/このブラウザの中にだけ下書きとして残ります/)).toBeInTheDocument();
  await new Promise(done => setTimeout(done, 50));
  for (const refused of ["/api/updates", "/api/providers", "/api/crypto/symbols"]) expect(asked.filter(u => u.startsWith(refused))).toEqual([]);
});
