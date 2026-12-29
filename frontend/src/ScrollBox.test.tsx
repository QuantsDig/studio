import { render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ScrollBox } from "./ScrollBox";

afterEach(() => vi.unstubAllGlobals());

/** A box wider inside than outside says so in a line (the edge shadow alone is not a cue); one that fits says nothing. */
it("says the table scrolls sideways only while it overflows", () => {
  const widths = { scrollWidth: 456, clientWidth: 335 };
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  const original = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollWidth");
  Object.defineProperty(HTMLElement.prototype, "scrollWidth", { configurable: true, get: () => widths.scrollWidth });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => widths.clientWidth });
  try {
    const { unmount } = render(<ScrollBox><table><tbody><tr><td>x</td></tr></tbody></table></ScrollBox>);
    expect(screen.getByText("表は横にスクロールできます（右に続きがあります）。")).toBeInTheDocument();
    unmount();
    widths.scrollWidth = 300;
    render(<ScrollBox><table><tbody><tr><td>x</td></tr></tbody></table></ScrollBox>);
    expect(screen.queryByText(/横にスクロールできます/)).toBeNull();
  } finally {
    if (original) Object.defineProperty(HTMLElement.prototype, "scrollWidth", original); else delete (HTMLElement.prototype as unknown as Record<string, unknown>).scrollWidth;
    delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
  }
});
