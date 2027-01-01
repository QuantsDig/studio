import { useState } from "react";
import { clearDrafts, draftKeys } from "./strategyDraft";
import { t } from "./i18n";

/**
 * The public demo's first page: where the expression being edited is kept (this browser only, not the server) and the way to remove it.
 * Only the drafts are removed; the button is there while one is kept, and asks once before it removes.
 */
export function DemoDrafts() {
  const [kept, setKept] = useState(() => draftKeys().length);
  const [sure, setSure] = useState(false);
  const [gone, setGone] = useState(false);
  return <div className="demo-drafts" role="note">
    <p className="muted">{t("shell.home.draftWhere")}</p>
    {kept > 0 && !sure && <p>{t("shell.home.draftKept")} <button type="button" className="secondary" onClick={() => setSure(true)}>{t("shell.home.draftClear")}</button></p>}
    {kept > 0 && sure && <p role="alert">{t("shell.home.draftSure")} <button type="button" onClick={() => { clearDrafts(); setKept(draftKeys().length); setSure(false); setGone(true); }}>{t("shell.home.draftYes")}</button>{" "}
      <button type="button" className="secondary" onClick={() => setSure(false)}>{t("shell.home.draftNo")}</button></p>}
    {gone && kept === 0 && <p role="status">{t("shell.home.draftGone")}</p>}
  </div>;
}
