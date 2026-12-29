import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NamedUnits, sharesOf } from "./NamedUnits";

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });

describe("NamedUnits", () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it("reads whole shares, full-width digits and commas too, and refuses the rest in words", () => {
    expect(sharesOf("10")).toEqual({ shares: 10 });
    expect(sharesOf("１，０００")).toEqual({ shares: 1000 });
    expect(sharesOf("").error).toMatch("株数を入れて");
    expect(sharesOf("1.5").error).toMatch("整数");
    expect(sharesOf("0").error).toMatch("1〜1,000,000");
    expect(sharesOf("1000001").error).toMatch("1〜1,000,000");
  });

  it("shows the unit each named instrument was counted in and saves a new one from the first day", async () => {
    const sent: unknown[] = [];
    vi.stubGlobal("fetch", vi.fn(async (_url: string, init?: RequestInit) => {
      sent.push(JSON.parse(String(init?.body)));
      return json({ added: 1, same: 0, rows: [{ code: "1305", from: "1970-01-01", shares: 1 }] });
    }));
    render(<NamedUnits units={[{ code: "1305", shares: 100, source: "usual" }, { code: "7203", shares: 100, source: "person" }]} />);
    expect(screen.getByText("1305").closest("tr")?.textContent).toContain("既定の100株");
    expect(screen.getByText("7203").closest("tr")?.textContent).toContain("入れた値");
    // Back to the usual only where a row was put in.
    expect(screen.getAllByRole("button", { name: "既定の100株に戻す" })).toHaveLength(1);
    fireEvent.change(screen.getByLabelText("1305の1単元の株数"), { target: { value: "1" } });
    fireEvent.click(screen.getAllByRole("button", { name: "保存" })[0]);
    expect(await screen.findByText("単位を直しました。再試算すると新しい単位で数えます。")).toBeTruthy();
    // No `from`: the Service holds it from the first day.
    expect(sent).toEqual([{ rows: [{ code: "1305", shares: 1 }] }]);
  });

  it("says a unit of the table the build carries is the bundled table's, and lets a person put it back to 100", () => {
    render(<NamedUnits units={[{ code: "1570", shares: 1, source: "bundled" }, { code: "1305", shares: 100, source: "usual" }]} />);
    const row = screen.getByText("1570").closest("tr")?.textContent ?? "";
    expect(row).toContain("1株");
    expect(row).toContain("同梱の表");
    expect(row).not.toContain("（既定の100株）");
    // A person's word stands over the table: back to the usual is offered for it, not for a code nobody said anything of.
    expect(screen.getAllByRole("button", { name: "既定の100株に戻す" })).toHaveLength(1);
  });

  it("puts a unit back to the usual 100 shares with null", async () => {
    const sent: unknown[] = [];
    vi.stubGlobal("fetch", vi.fn(async (_url: string, init?: RequestInit) => {
      sent.push(JSON.parse(String(init?.body)));
      return json({ added: 1, same: 0, rows: [] });
    }));
    render(<NamedUnits units={[{ code: "7203", shares: 10, source: "person" }]} />);
    fireEvent.click(screen.getByRole("button", { name: "既定の100株に戻す" }));
    expect(await screen.findByText("保存: 既定の100株に戻す")).toBeTruthy();
    expect(sent).toEqual([{ rows: [{ code: "7203", shares: null }] }]);
  });

  it("says why a save was refused and sends nothing for a number it cannot read", async () => {
    const fetch = vi.fn(async () => json({ error: { code: "FORBIDDEN", message: "local only" } }, 403));
    vi.stubGlobal("fetch", fetch);
    render(<NamedUnits units={[{ code: "1305", shares: 100, source: "usual" }]} />);
    fireEvent.change(screen.getByLabelText("1305の1単元の株数"), { target: { value: "abc" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect((await screen.findByRole("alert")).textContent).toMatch("整数");
    expect(fetch).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("1305の1単元の株数"), { target: { value: "1" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(await screen.findByText(/自宅LANの端末からは入れられません/)).toBeTruthy();
  });

  it("offers no field on synthetic data, and nothing for a Strategy that names no instrument", () => {
    const { container, rerender } = render(<NamedUnits units={[{ code: "1305", shares: 100, source: "usual" }]} demo />);
    expect(screen.getByText("合成データの間は直せません")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "保存" })).toBeNull();
    rerender(<NamedUnits units={[]} />);
    expect(container.textContent).toBe("");
  });
});
