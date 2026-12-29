import { act, renderHook } from "@testing-library/react";
import { expect, it } from "vitest";
import { useBars, type BarsRead } from "./FxView";

const MINUTE = 60_000;
const T = Date.UTC(2026, 11, 22, 0, 0);

/** 2026-12-22: a read stopped by a change of span, where the next span needs no read, left 「読み込み中…」 on. */
it("leaves nothing loading when a read is stopped by a span that needs no read", async () => {
  const never: BarsRead = (_p, _f, _a, _b, signal) => new Promise((_, reject) => signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))));
  const { result, rerender } = renderHook(({ span }) => useBars("USD_JPY", "m1", span, T - 3 * 60 * MINUTE, T, never),
    { initialProps: { span: { from: T - 60 * MINUTE, to: T } } });
  await act(async () => { await new Promise(r => setTimeout(r, 10)); });
  expect(result.current.loading).toBe(true);
  // A span after the end: nothing to read.
  rerender({ span: { from: T + 600 * MINUTE, to: T + 660 * MINUTE } });
  await act(async () => { await new Promise(r => setTimeout(r, 10)); });
  expect(result.current.loading).toBe(false);
});
