import { render, screen } from "@testing-library/react";
import { Component, Suspense, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { lazyScreen } from "./lazyScreen";

class Caught extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  render() { return this.state.failed ? <p>読めませんでした</p> : this.props.children; }
}

describe("lazyScreen", () => {
  afterEach(() => { sessionStorage.clear(); vi.restoreAllMocks(); });

  it("draws the screen once its file has come", async () => {
    const Page = lazyScreen(() => Promise.resolve({ default: () => <p>画面</p> }));
    render(<Suspense fallback={<p>読み込んでいます…</p>}><Page /></Suspense>);
    expect(await screen.findByText("画面")).toBeTruthy();
  });

  it("loads the page again once when a file of an older build is missing, not in a loop", async () => {
    const reload = vi.fn();
    vi.spyOn(window, "location", "get").mockReturnValue({ ...window.location, reload } as Location);
    vi.spyOn(console, "error").mockImplementation(() => {});
    const missing = () => Promise.reject(new Error("Failed to fetch dynamically imported module"));
    const First = lazyScreen(missing);
    const first = render(<Caught><Suspense fallback={<p>読み込んでいます…</p>}><First /></Suspense></Caught>);
    await vi.waitFor(() => expect(reload).toHaveBeenCalledTimes(1));
    first.unmount();
    // The page loaded again fails again: shown as an error, not loaded a third time.
    const Second = lazyScreen(missing);
    render(<Caught><Suspense fallback={<p>読み込んでいます…</p>}><Second /></Suspense></Caught>);
    expect(await screen.findByText("読めませんでした")).toBeTruthy();
    expect(reload).toHaveBeenCalledTimes(1);
  });
});
