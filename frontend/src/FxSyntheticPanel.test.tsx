import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import FxSyntheticPanel from "./FxSyntheticPanel";
import type { Snapshot } from "./api";

afterEach(() => vi.unstubAllGlobals());
const snap = (on: boolean, demo = false) => ({ demo, fx_synthetic: { on, pair: "XTS_JPY", shown_as: "DIG/JPY" } }) as unknown as Snapshot;
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });

it("turns the made-up pair on with the person's confirmation and reads the state again", async () => {
  const bodies: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => { bodies.push([url, JSON.parse(String(init?.body))]); return json({ fx_synthetic: { on: true } }); }));
  const changed = vi.fn();
  render(<FxSyntheticPanel snapshot={snap(false)} changed={changed} />);
  expect(screen.getByText(/出していません/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "DIG/JPY を出す" }));
  await waitFor(() => expect(changed).toHaveBeenCalled());
  expect(bodies).toEqual([["/api/fx/synthetic", { on: true, human_confirmed: true }]]);
});

it("says in words why it was refused away from this machine's screen, and shows nothing for a Service without it", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json({ error: { code: "LAN_LOCAL_ONLY", message: "x" } }, 403)));
  render(<FxSyntheticPanel snapshot={snap(true)} changed={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "DIG/JPY を外す" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("自宅LANの端末からはできません");
  const { container } = render(<FxSyntheticPanel snapshot={{ demo: false } as unknown as Snapshot} changed={() => {}} />);
  expect(container).toBeEmptyDOMElement();
});

it("cannot be turned on while the install's demo is on", () => {
  render(<FxSyntheticPanel snapshot={snap(false, true)} changed={() => {}} />);
  expect(screen.getByRole("button", { name: "DIG/JPY を出す" })).toBeDisabled();
});
