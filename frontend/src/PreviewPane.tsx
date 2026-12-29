import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { t, useLang } from "./i18n";

/**
 * The 確認 and the 試算 of the edit screen in one pane (旧番号 2192). Where the window is narrower than WIDE the pane is a strip fixed at the
 * bottom (above the save bar), so the chart is beside the script while it is edited; from WIDE up it is just the two parts under the
 * script, as before. Which of the two it is, is CSS alone (strategies.css): the script's editor is never rebuilt on the way, so a
 * window dragged across the width keeps what was typed, the caret, the focus and what the 確認 shows.
 */
export const PANE_WIDE = 1200;

const OPEN_KEY = "qrp.strategy.pane.open";
const HEIGHT_KEY = "qrp.strategy.pane.height";
const WIDTH_KEY = "qrp.strategy.pane.width";
const EDITOR_KEY = "qrp.strategy.pane.editor";
export const PANE_MIN = 120;
export const PANE_DEFAULT = 320;
/** What the strip leaves of the window for the script above it: the nav (3rem), the save bar (about 4rem) and a few lines. */
const PANE_ROOM = 300;
const PANE_STEP = 40;
/** Side by side (from PANE_WIDE up): the pane's width, and what the script's column keeps of the window. */
export const SIDE_MIN = 400;
/** What the script's column keeps at the least (the pane is never wider than leaves it this), and what `main` is at the widest (strategies.css). */
export const SCRIPT_MIN = 560;
const MAIN_MAX = 1760;
const MAIN_PADDING = 32;
const SPLIT_GAP = 15;

const read = (key: string): string | null => { try { return localStorage.getItem(key); } catch { return null; } };
const write = (key: string, value: string) => { try { localStorage.setItem(key, value); } catch { /* the size is just not remembered */ } };

/** The tallest the strip may be in a window of this height. */
export const paneMax = (windowHeight: number) => Math.max(PANE_MIN, windowHeight - PANE_ROOM);
export const clampPane = (height: number, windowHeight: number) => Math.round(Math.min(paneMax(windowHeight), Math.max(PANE_MIN, height)));
/** The widest the pane may be beside the script in a window of this width. */
export const sideMax = (windowWidth: number) => Math.max(SIDE_MIN, Math.min(windowWidth, MAIN_MAX) - MAIN_PADDING - SPLIT_GAP - SCRIPT_MIN);
export const clampSide = (width: number, windowWidth: number) => Math.round(Math.min(sideMax(windowWidth), Math.max(SIDE_MIN, width)));

/** Whether the strip is open and how tall (kept in this browser). On a phone it starts folded: the script comes first there. */
export function usePane(): {
  open: boolean; setOpen: (open: boolean) => void; height: number; setHeight: (height: number) => void;
  width: number; setWidth: (width: number) => void; editorFolded: boolean; setEditorFolded: (folded: boolean) => void;
} {
  const [open, setOpenState] = useState(() => {
    const saved = read(OPEN_KEY);
    return saved === null ? (typeof innerWidth === "number" ? innerWidth > 640 : true) : saved === "1";
  });
  const [height, setHeightState] = useState(() => {
    const saved = Number(read(HEIGHT_KEY));
    // Not set yet: about the lower 45% of the window (what is left above it is the script).
    return Number.isFinite(saved) && saved > 0 ? saved : typeof innerHeight === "number" && innerHeight > 0 ? Math.round(innerHeight * .45) : PANE_DEFAULT;
  });
  const [width, setWidthState] = useState(() => {
    const saved = Number(read(WIDTH_KEY));
    return Number.isFinite(saved) && saved > 0 ? saved : typeof innerWidth === "number" && innerWidth > 0 ? Math.round(innerWidth * .45) : 480;
  });
  const [editorFolded, setEditorFoldedState] = useState(() => read(EDITOR_KEY) === "1");
  return {
    open, height, width, editorFolded,
    setWidth: next => { setWidthState(next); write(WIDTH_KEY, String(next)); },
    setEditorFolded: next => { setEditorFoldedState(next); write(EDITOR_KEY, next ? "1" : "0"); },
    setOpen: next => { setOpenState(next); write(OPEN_KEY, next ? "1" : "0"); },
    setHeight: next => { setHeightState(next); write(HEIGHT_KEY, String(next)); },
  };
}

/** The pane: a head (the handle to drag, the fold, one line of what is in it) over a body that scrolls in the strip. */
export function PreviewPane({ pane, summary, children }: { pane: ReturnType<typeof usePane>; summary?: string; children: ReactNode }) {
  useLang();
  const drag = useRef<{ y: number; height: number } | null>(null);
  const dragSide = useRef<{ x: number; width: number } | null>(null);
  const [windowHeight, setWindowHeight] = useState(() => typeof innerHeight === "number" ? innerHeight : 800);
  const [windowWidth, setWindowWidth] = useState(() => typeof innerWidth === "number" ? innerWidth : 1280);
  useEffect(() => {
    const on = () => { setWindowHeight(innerHeight); setWindowWidth(innerWidth); };
    addEventListener("resize", on);
    return () => removeEventListener("resize", on);
  }, []);
  const shown = clampPane(pane.height, windowHeight);
  const side = clampSide(pane.width, windowWidth);
  // The strip sits on the save bar, which is taller where its words wrap (a phone): the height it has is read, not assumed.
  const wrap = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const root = wrap.current?.closest<HTMLElement>(".strategy-edit");
    const bar = root?.querySelector<HTMLElement>(".strategy-save-bar");
    if (!root || !bar) return;
    const read = () => root.style.setProperty("--save-h", `${bar.offsetHeight}px`);
    read();
    if (typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(read);
    watch.observe(bar);
    return () => { watch.disconnect(); root.style.removeProperty("--save-h"); };
  }, []);
  // What the strip covers of the window's foot is handed to the page (`--strip-h`), so that the script's editor is never taller than the room above the strip:
  // a line typed in a long script then stays in the part of the window that shows. Nothing is covered where the pane is not fixed.
  const strip = useRef<HTMLElement>(null);
  useEffect(() => {
    const root = wrap.current?.closest<HTMLElement>(".strategy-edit");
    const element = strip.current;
    if (!root || !element) return;
    const read = () => root.style.setProperty("--strip-h", getComputedStyle(element).position === "fixed" ? `${element.offsetHeight}px` : "0px");
    read();
    addEventListener("resize", read);
    const watch = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(read);
    watch?.observe(element);
    return () => { removeEventListener("resize", read); watch?.disconnect(); root.style.removeProperty("--strip-h"); };
  }, []);
  // Beside the script the column sticks under the row of sections once the page is scrolled to it; before that it starts lower, and its height is what is left of the window
  // from where it starts (not from where it sticks), so that its foot is not behind the save bar at the top of the page.
  useEffect(() => {
    const element = wrap.current;
    if (!element) return;
    let frame = 0;
    const read = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const bar = document.querySelector<HTMLElement>(".strategy-save-bar");
        if (getComputedStyle(element).position !== "sticky" || !bar) { element.style.removeProperty("--pane-avail"); return; }
        const top = Math.max(element.getBoundingClientRect().top, parseFloat(getComputedStyle(element).top) || 0);
        element.style.setProperty("--pane-avail", `${Math.max(PANE_MIN, Math.floor(innerHeight - top - bar.offsetHeight - 12))}px`);
      });
    };
    read();
    addEventListener("scroll", read, { passive: true });
    addEventListener("resize", read);
    return () => { cancelAnimationFrame(frame); removeEventListener("scroll", read); removeEventListener("resize", read); };
  }, []);
  // Opened as a strip or a side column, the pane starts at the chart (under the instrument bar, which stays): the period rows above it are one scroll away. Once, when the chart is first there.
  const body = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const element = body.current;
    if (!pane.open || !element) return;
    const settle = () => {
      // A strip fixed at the bottom, or a column that stays beside the script (not the plain order under it).
      const place = element.closest(".strategy-pane-wrap");
      if (!element.parentElement || !place || (getComputedStyle(element.parentElement).position !== "fixed" && getComputedStyle(place).position !== "sticky")) return;
      const bar = element.querySelector(".strategy-trace-bar");
      const chart = element.querySelector("svg[role=img]");
      if (!bar || !chart) return;
      // The chart's top under the bar that stays (a little above it, where the legend and the title of the chart are).
      if (element.scrollTop === 0) element.scrollTop = Math.max(0, chart.getBoundingClientRect().top - element.getBoundingClientRect().top - bar.getBoundingClientRect().height - 84);
      watch.disconnect();
    };
    const watch = new MutationObserver(settle);
    watch.observe(element, { childList: true, subtree: true });
    settle();
    return () => watch.disconnect();
  }, [pane.open]);
  const onDown = (event: ReactPointerEvent<HTMLElement>) => {
    drag.current = { y: event.clientY, height: shown };
    event.currentTarget.setPointerCapture?.(event.pointerId);
    event.preventDefault();
  };
  const onMove = (event: ReactPointerEvent<HTMLElement>) => {
    if (drag.current) pane.setHeight(clampPane(drag.current.height + drag.current.y - event.clientY, windowHeight));
  };
  const onUp = () => { drag.current = null; };
  const onKey = (event: KeyboardEvent<HTMLElement>) => {
    const by = event.key === "ArrowUp" ? PANE_STEP : event.key === "ArrowDown" ? -PANE_STEP : 0;
    if (event.key === "Home") pane.setHeight(PANE_MIN);
    else if (event.key === "End") pane.setHeight(paneMax(windowHeight));
    else if (by) pane.setHeight(clampPane(shown + by, windowHeight));
    else return;
    event.preventDefault();
  };
  // Side by side the same, from the side: a drag to the left widens the pane; the arrows left and right, Home and End.
  const onSideDown = (event: ReactPointerEvent<HTMLElement>) => {
    dragSide.current = { x: event.clientX, width: side };
    event.currentTarget.setPointerCapture?.(event.pointerId);
    event.preventDefault();
  };
  const onSideMove = (event: ReactPointerEvent<HTMLElement>) => {
    if (dragSide.current) pane.setWidth(clampSide(dragSide.current.width + dragSide.current.x - event.clientX, windowWidth));
  };
  const onSideUp = () => { dragSide.current = null; };
  const onSideKey = (event: KeyboardEvent<HTMLElement>) => {
    const by = event.key === "ArrowLeft" ? PANE_STEP : event.key === "ArrowRight" ? -PANE_STEP : 0;
    if (event.key === "Home") pane.setWidth(SIDE_MIN);
    else if (event.key === "End") pane.setWidth(sideMax(windowWidth));
    else if (by) pane.setWidth(clampSide(side + by, windowWidth));
    else return;
    event.preventDefault();
  };
  return <div className="strategy-pane-wrap" ref={wrap} data-open={pane.open ? "true" : "false"} style={{ "--pane-h": `${shown}px`, "--pane-w": `${side}px` } as CSSProperties}>
    <section className="strategy-pane" ref={strip} aria-label={t("pane.label")}>
    <div className="strategy-pane-head">
      {pane.open && <div className="strategy-pane-grip" role="separator" aria-orientation="horizontal" tabIndex={0} aria-label={t("pane.grip")}
        aria-valuemin={PANE_MIN} aria-valuemax={paneMax(windowHeight)} aria-valuenow={shown}
        onPointerDown={onDown} onPointerMove={onMove} onPointerUp={onUp} onPointerCancel={onUp} onKeyDown={onKey} />}
      <button type="button" className="strategy-pane-toggle" aria-expanded={pane.open} aria-controls="strategy-pane-body" onClick={() => pane.setOpen(!pane.open)}>
        <span aria-hidden="true">{pane.open ? "▾" : "▴"}</span> {t("pane.title")}
      </button>
      {!pane.open && summary && <span className="muted strategy-pane-summary">{summary}</span>}
      {/* Side by side: the handle on the pane's left edge, and the fold of the script's column (the pane then takes the whole width; the editor stays where it is, hidden). */}
      <div className="strategy-pane-vgrip" role="separator" aria-orientation="vertical" tabIndex={0} aria-label={t("pane.vgrip")}
        aria-valuemin={SIDE_MIN} aria-valuemax={sideMax(windowWidth)} aria-valuenow={side}
        onPointerDown={onSideDown} onPointerMove={onSideMove} onPointerUp={onSideUp} onPointerCancel={onSideUp} onKeyDown={onSideKey} />
      <button type="button" className="strategy-pane-editor-toggle" aria-pressed={pane.editorFolded} onClick={() => pane.setEditorFolded(!pane.editorFolded)}>
        {pane.editorFolded ? t("pane.editorOpen") : t("pane.editorFold")}
      </button>
    </div>
    <div className="strategy-pane-body" id="strategy-pane-body" ref={body}>{children}</div>
    </section>
    {/* What the strip covers of the page's foot, so that the last of the page can still be scrolled to above it. */}
    <div className="strategy-pane-room" aria-hidden="true" />
  </div>;
}
