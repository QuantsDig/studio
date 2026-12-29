import type { ProviderItem } from "./api";

/** A provider as `/api/providers` gives it (tests only). */
export function provider(fields: Partial<ProviderItem> = {}): ProviderItem {
  return {
    name: "ibkr", origin: "user", version: "0.1.0", protocol: { min: "0.1", max: "0.1" },
    approval: "APPROVED", fingerprint: "ab".repeat(32), approved_fingerprint: "ab".repeat(32),
    launch: { mode: "attach", endpoint: { kind: "uds", path: "run/ibkr.sock" } },
    needs: ["IB Gateway"], spec: null, verified_on_real_account: false,
    params: [{ name: "port", label: "ポート", kind: "port", required: true, default: null }],
    values: { port: "4002" }, missing_params: [],
    connection: { state: "READY", since: "2026-11-21T01:00:00Z", last_rx_at: "2026-11-21T01:00:05Z" },
    last_check: null,
    ...fields,
  };
}

type Call = { method: string; url: string; body?: Record<string, unknown> };

/** A stand-in Service: `answers` by "METHOD url"; unlisted GETs of /api/providers give `providers`. */
export function serveProviders(providers: ProviderItem[], answers: Record<string, (body: Record<string, unknown>) => [number, unknown]> = {}) {
  const calls: Call[] = [];
  const fetch = async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url: String(url), body });
    const answer = answers[`${method} ${url}`];
    const [status, value] = answer ? answer(body ?? {})
      : url === "/api/providers" ? [200, { providers }]
        : [200, { accounts: [] }];
    return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
  };
  return { calls, fetch };
}
