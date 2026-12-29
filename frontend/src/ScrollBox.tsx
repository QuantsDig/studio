import { useEffect, useRef, useState, type ReactNode } from "react";

/**
 * A table's box that scrolls sideways when the table is wider than it: with the edge shadow (styles.css `.asset-scroll`) and,
 * only while the table really overflows, one line saying so (the shadow alone was not a cue a finger finds).
 */
export function ScrollBox({ children, label }: { children: ReactNode; label?: string }) {
  const box = useRef<HTMLDivElement>(null);
  const [overflows, setOverflows] = useState(false);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setOverflows(el.scrollWidth > el.clientWidth + 1);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    if (el.firstElementChild) observer.observe(el.firstElementChild);
    return () => observer.disconnect();
  }, []);
  return <>
    {overflows && <p className="muted scroll-hint">{label ?? "表は横にスクロールできます（右に続きがあります）。"}</p>}
    <div className="asset-scroll" ref={box}>{children}</div>
  </>;
}
