import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { lookForNewBuild, MOVE_LOOK_MS, reloadAtMove, resetNewBuild, scriptOf } from "./newBuild";
import { navigate } from "./nav";

const page = (src: string) => `<!doctype html><html><head><script type="module" crossorigin src="${src}"></script></head><body><div id="root"></div></body></html>`;

function loadedWith(src: string | null) {
  document.head.querySelectorAll("script").forEach(s => s.remove());
  if (src === null) return;
  const s = document.createElement("script");
  s.type = "module"; s.setAttribute("src", src);
  document.head.appendChild(s);
}

function serves(html: string | Error) {
  const fetchMock = vi.fn(() => html instanceof Error ? Promise.reject(html) : Promise.resolve(new Response(html, { status: 200 })));
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

describe("newBuild", () => {
  beforeEach(() => resetNewBuild());
  afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); loadedWith(null); });

  it("reads the built page's module script", () => {
    expect(scriptOf(page("/assets/index-AbC123.js"))).toBe("/assets/index-AbC123.js");
    expect(scriptOf(`<script type="module" src="/src/main.tsx"></script>`)).toBeNull();
    expect(scriptOf("<html></html>")).toBeNull();
  });

  it("knows a newer screen when the served script differs, and the next move loads the page anew", async () => {
    loadedWith("/assets/index-old.js");
    const fetchMock = serves(page("/assets/index-new.js"));
    await lookForNewBuild(1);
    expect(fetchMock).toHaveBeenCalledWith("/", expect.objectContaining({ cache: "no-store" }));
    expect(reloadAtMove(2)).toBe(true);
    const assign = vi.fn();
    vi.spyOn(window, "location", "get").mockReturnValue({ ...window.location, assign } as Location);
    const push = vi.spyOn(history, "pushState");
    navigate("/fx");
    expect(assign).toHaveBeenCalledWith("/fx");
    expect(push).not.toHaveBeenCalled();
  });

  it("stays when the same screen is served", async () => {
    loadedWith("/assets/index-same.js");
    serves(page("/assets/index-same.js"));
    await lookForNewBuild(1);
    expect(reloadAtMove(2)).toBe(false);
  });

  it("does nothing under the development server (no built script to compare)", async () => {
    loadedWith("/src/main.tsx");
    const fetchMock = serves(page("/assets/index-new.js"));
    await lookForNewBuild(1);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(reloadAtMove(MOVE_LOOK_MS * 2)).toBe(false);
  });

  it("a failed look changes nothing", async () => {
    loadedWith("/assets/index-old.js");
    serves(new Error("offline"));
    await lookForNewBuild(1);
    expect(reloadAtMove(2)).toBe(false);
  });

  it("a move looks again at most once in MOVE_LOOK_MS", async () => {
    loadedWith("/assets/index-old.js");
    const fetchMock = serves(page("/assets/index-old.js"));
    await lookForNewBuild(1000);
    reloadAtMove(1000 + MOVE_LOOK_MS - 1);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    reloadAtMove(1000 + MOVE_LOOK_MS);
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });
});
