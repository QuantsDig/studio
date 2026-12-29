import { useEffect, useState } from "react";
import type { ScreenChange } from "./screenBridge";
import { useT } from "./i18n";
import { modelContext, onWebMcpChange, startWebMcp } from "./webMcp";
import "./web-mcp-notice.css";

/**
 * Registers the screen's tools where the browser offers WebMCP (webMcp.ts), and shows what a tool did to the screen in one line
 * above it, with its undo. Where the browser offers none, it shows nothing and registers nothing.
 */
export function WebMcpNotice() {
  const t = useT();
  const [change, setChange] = useState<ScreenChange>();
  useEffect(() => {
    if (!modelContext()) return;
    const quiet = onWebMcpChange(setChange);
    const stop = startWebMcp();
    return () => { stop(); quiet(); };
  }, []);
  return change ? <div className="ask-change" role="status">
    <span>{change.text}</span>
    {change.undo && <button type="button" className="secondary" onClick={() => { change.undo!(); setChange(undefined); }}>{t("mcp.undo")}</button>}
    <button type="button" className="secondary ask-change-close" aria-label={t("mcp.close")} onClick={() => setChange(undefined)}>×</button>
  </div> : null;
}
