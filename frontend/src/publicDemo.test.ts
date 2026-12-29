import { afterEach, expect, it, vi } from "vitest";

afterEach(() => { document.head.querySelectorAll('meta[name="qrp-public-demo"]').forEach(m => m.remove()); vi.resetModules(); });

it("knows the public demo before any call where the page says so (deploy/web-demo/build.sh, 旧番号 1583)", async () => {
  const meta = document.createElement("meta");
  meta.name = "qrp-public-demo"; meta.content = "1";
  document.head.appendChild(meta);
  vi.resetModules();
  const m = await import("./publicDemo");
  expect(m.PAGE_SAYS_PUBLIC_DEMO).toBe(true);
  expect(m.isPublicDemo()).toBe(true);
});

it("knows nothing of it on a page that does not say so (the Service of one's own machine)", async () => {
  vi.resetModules();
  const m = await import("./publicDemo");
  expect(m.PAGE_SAYS_PUBLIC_DEMO).toBe(false);
  expect(m.isPublicDemo()).toBe(false);
});
