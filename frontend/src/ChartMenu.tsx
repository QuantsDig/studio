import { useEffect, type CSSProperties } from "react";
import { useT } from "./i18n";

/** One choice in a chart's menu: a switch (`check`) or one of several (`radio`, the items of a section). */
export type MenuItem = {
  label: string;
  checked: boolean;
  onSelect: () => void;
  kind?: "check" | "radio" | "action";
  /** A line of small print under the label (what a mark means). */
  note?: string;
};
export type MenuSection = { heading?: string; items: MenuItem[] };
/** Where the menu opens: px from the chart's top left corner. */
export type MenuAt = { x: number; y: number };

/** Press and hold for this long (ms) to open a chart's menu on a touch screen (a browser has no long-press event of its own on iOS). */
export const LONG_PRESS_MS = 500;
/** A finger that moves farther than this (px) is panning, not holding. */
export const LONG_PRESS_SLOP = 10;

/**
 * The menu of one chart: its switches and choices in a small panel at the pointer (a bottom sheet on a narrow
 * screen). It stays open while items are switched, and closes on 閉じる, Escape or a press outside.
 */
export function ChartMenuPopup({ title, sections, at, onClose }: { title: string; sections: MenuSection[]; at: MenuAt; onClose: () => void }) {
  const t = useT();
  useEffect(() => {
    const on = (event: KeyboardEvent) => { if (event.key === "Escape") onClose(); };
    document.addEventListener("keydown", on);
    return () => document.removeEventListener("keydown", on);
  }, [onClose]);
  const style = { "--menu-x": `${Math.round(at.x)}px`, "--menu-y": `${Math.round(at.y)}px` } as CSSProperties;
  return <>
    <div className="strategy-chart-menu-backdrop" onClick={event => { event.stopPropagation(); onClose(); }}
      onContextMenu={event => { event.preventDefault(); onClose(); }} />
    <div className="strategy-chart-menu" role="group" aria-label={title} style={style}>
      {sections.map((section, s) => <div key={s} className="strategy-chart-menu-section" role={section.items.some(i => i.kind === "radio") ? "radiogroup" : "group"} aria-label={section.heading}>
        {section.heading && <strong>{section.heading}</strong>}
        {section.items.map(item => item.kind === "action"
          ? <button key={item.label} type="button" className="link strategy-chart-menu-action" onClick={() => { item.onSelect(); onClose(); }}>{item.label}{item.note && <small className="muted">{item.note}</small>}</button>
          : <label key={item.label} className="strategy-chart-menu-item">
          <input type={item.kind === "radio" ? "radio" : "checkbox"} name={`menu-${s}`} checked={item.checked} onChange={item.onSelect} />
          <span>{item.label}{item.note && <small className="muted">{item.note}</small>}</span>
        </label>)}
      </div>)}
      <button type="button" className="secondary strategy-chart-menu-close" onClick={onClose}>{t("modal.close")}</button>
    </div>
  </>;
}
