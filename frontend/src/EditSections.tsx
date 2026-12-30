import { useEffect, useState, type ReactNode } from "react";
import { keyOf, t, useLang } from "./i18n";

/** The parts of the edit screen, top to bottom: what the reader makes, checks on every instrument, and tries as a whole. */
export const SECTIONS = [
  { id: "make", title: keyOf("strat.make") },
  { id: "check", title: keyOf("strat.check") },
  { id: "trial", title: keyOf("strat.trial") },
] as const;
export type SectionId = typeof SECTIONS[number]["id"];

const KEY = "qrp.strategy.sections";

/** Which sections are folded (kept in this browser: a convenience, not state anyone else needs). */
export function useFolded(): [ReadonlySet<SectionId>, (id: SectionId, folded: boolean) => void] {
  const [folded, setFolded] = useState<ReadonlySet<SectionId>>(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(KEY) ?? "[]") as unknown;
      return new Set(Array.isArray(saved) ? SECTIONS.map(s => s.id).filter(id => saved.includes(id)) : []);
    } catch { return new Set(); }
  });
  const set = (id: SectionId, isFolded: boolean) => setFolded(current => {
    const next = new Set(current);
    if (isFolded) next.add(id); else next.delete(id);
    try { localStorage.setItem(KEY, JSON.stringify([...next])); } catch { /* the folds just are not remembered */ }
    return next;
  });
  return [folded, set];
}

export const sectionElementId = (id: SectionId) => `strategy-section-${id}`;

/**
 * The section the reader is in: the last whose top has passed the line under the nav (none known without IntersectionObserver).
 * While the 確認 and the 試算 are the strip at the bottom or the column at the side (PreviewPane), they do not move with the window: the part
 * the pane is scrolled to is the one the reader is in while it is open (always, at the side), and the 作る while the strip is folded. `paneOpen` is read again on a change.
 */
export function useActiveSection(paneOpen = true): SectionId {
  const [active, setActive] = useState<SectionId>("make");
  useEffect(() => {
    const on = () => {
      const pane = document.querySelector(".strategy-pane");
      const side = document.querySelector(".strategy-pane-wrap");
      const sideBySide = Boolean(side && getComputedStyle(side).position === "sticky");
      if (pane && (sideBySide || getComputedStyle(pane).position === "fixed")) {
        if (!paneOpen && !sideBySide) { setActive("make"); return; }
        const top = (document.querySelector(".strategy-pane-body")?.getBoundingClientRect().top ?? 0) + 24;
        let found: SectionId = "check";
        for (const s of SECTIONS) {
          const el = s.id === "make" ? null : document.getElementById(sectionElementId(s.id));
          if (el && el.getBoundingClientRect().top <= top) found = s.id;
        }
        setActive(found);
        return;
      }
      const line = 90;
      let found: SectionId = "make";
      for (const s of SECTIONS) {
        const el = document.getElementById(sectionElementId(s.id));
        if (el && el.getBoundingClientRect().top <= line) found = s.id;
      }
      // At the foot of the page the last parts cannot reach the line under the nav (a press on 試算 scrolls to the end and stops):
      // the last section whose top is on the screen is the one the reader is in.
      const root = document.documentElement;
      if (root.scrollHeight > innerHeight + 8 && innerHeight + scrollY >= root.scrollHeight - 4) {
        for (const s of SECTIONS) {
          const el = document.getElementById(sectionElementId(s.id));
          if (el && el.getBoundingClientRect().top < innerHeight - 120) found = s.id;
        }
      }
      setActive(found);
    };
    on();
    // The strip scrolls by itself: a scroll does not bubble, so it is heard on the way down.
    addEventListener("scroll", on, { passive: true, capture: true });
    addEventListener("resize", on);
    return () => { removeEventListener("scroll", on, true); removeEventListener("resize", on); };
  }, [paneOpen]);
  return active;
}

/** The row that stays at the top: a press goes to that section (and opens it when it is folded). */
export function SectionNav({ active, onGo }: { active: SectionId; onGo: (id: SectionId) => void }) {
  useLang();
  return <nav className="strategy-section-nav" aria-label={t("es.nav")}>
    {SECTIONS.map(s => <button key={s.id} type="button" className={`strategy-section-pill${active === s.id ? " on" : ""}`}
      aria-current={active === s.id ? "true" : undefined} onClick={() => onGo(s.id)}>{t(s.title)}</button>)}
  </nav>;
}

/**
 * Opens the folded parts around an element so that it can be reached (focus and scroll do nothing inside a closed part).
 * The part reports the opening itself (its toggle), so the kept fold follows.
 */
export function openFolds(element: Element | null): void {
  for (let at = element?.parentElement ?? null; at; at = at.parentElement) {
    if (at instanceof HTMLDetailsElement && !at.open) at.open = true;
  }
}

/**
 * One part of the screen, which folds. The line it shows folded says what is in it (a count or a headline, never a verdict).
 */
export function EditSection({ id, title, summary, folded, onFold, children }: {
  id: SectionId; title: string; summary?: string; folded: boolean; onFold: (folded: boolean) => void; children: ReactNode;
}) {
  return <details className="strategy-section" id={sectionElementId(id)} open={!folded} onToggle={event => onFold(!event.currentTarget.open)}>
    <summary><h2>{title}</h2>{summary && <span className="muted strategy-section-summary">{summary}</span>}</summary>
    <div className="strategy-section-body">{children}</div>
  </details>;
}

/** The bar fixed at the bottom: whether there is an unsaved edit, and the save (it asks how to keep it). */
/** `noSave`: why nothing is saved here (the public demo): said in place of the state, and no save button. */
export function SaveBar({ changed, canSave, reason, detail, guide, onSave, onTrial, noSave }: { changed: boolean; canSave: boolean; reason?: string; detail?: string; /** What the trial lacks, said beside its button after the button was pressed ("Not set: Holding limit", in the screen's language). */ guide?: string; onSave: (opener: HTMLElement) => void; /** Goes to the trial section and runs it (the edit screen's first view has no other button that tries the script). */ onTrial?: () => void; noSave?: string }) {
  useLang();
  return <div className="strategy-save-bar" role="region" aria-label={noSave ? t("strat.trial") : t("es.save")}>
    <span className="strategy-save-state" role="status">{noSave ? noSave : changed ? <><span className="strategy-save-dot" aria-hidden="true" />{detail ? t("es.unsavedDetail", { detail }) : t("es.unsaved")}</> : t("es.none")}</span>
    {!noSave && !canSave && reason && <span className="muted strategy-save-reason">{reason}</span>}
    {onTrial && guide && <span className="strategy-save-guide" role="status">{guide}</span>}
    {onTrial && <button type="button" className={noSave ? undefined : "secondary"} aria-label={t("es.trialAria")} title={t("es.trialTitle")} onClick={onTrial}>{t("trial.run")}</button>}
    {!noSave && <button type="button" disabled={!canSave} onClick={e => onSave(e.currentTarget)}>{t("es.review")}</button>}
  </div>;
}
