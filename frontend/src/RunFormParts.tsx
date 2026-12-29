import { useEffect, useRef, useState, type ReactNode } from "react";

/** One line under a field: what goes in it, with an example (the forms of an operation and a practice). */
export function FieldHint({ children }: { children: ReactNode }) {
  return <small className="muted field-hint">{children}</small>;
}

const FOLD_WAIT_MS = 2000;

/**
 * The conditions that start from their defaults (the costs, the candidates' conditions, the Strategy's numbers), folded under one
 * line that says what they are now. It opens by itself while one of them still needs a value, so nothing needed is hidden.
 */
export function MoreConditions({ summary, now, needed, known = true, children }: { summary: string; now: string; needed: boolean; known?: boolean; children: ReactNode }) {
  // Opened by a missing value, it stays open once the value is typed: closing under the reader's typing hid the field being typed in
  // The reader closes it with the summary.
  // A value that was only missing until the data settings arrived (the first drawing, before they are read) closes it again, as long as the
  // reader has not typed in it (it stayed open with 13 fields though every value was there).
  // `known`: the values it folds have been read. Until then it stays closed: opened for the moment the data settings were on their way, it
  // closed about 100ms later and the form jumped. A read that never answers decides after a while all the same.
  const [waited, setWaited] = useState(false);
  useEffect(() => { if (known) return; const t = setTimeout(() => setWaited(true), FOLD_WAIT_MS); return () => clearTimeout(t); }, [known]);
  const decided = known || waited;
  const [open, setOpen] = useState(decided && needed);
  const typed = useRef(false);
  useEffect(() => { if (!decided) return; if (needed) setOpen(true); else if (!typed.current) setOpen(false); }, [needed, decided]);
  return <details className="run-more" open={open} onToggle={e => setOpen(e.currentTarget.open)}>
    <summary>{summary}<span className="muted run-more-now">{needed ? "（入れていない欄があります）" : `（${now}）`}</span></summary>
    <div className="strategy-filters" onInput={() => { typed.current = true; }} onChange={() => { typed.current = true; }}>{children}</div>
  </details>;
}

/**
 * The line under a field that starts from the data settings (最低単元数・買付対象の予算): where its first value comes from, or, while the data
 * settings have none, that they have none and where they are set (an empty field said 「データ設定の値です」).
 */
export function SettingsHint({ from, example }: { from: boolean; example: string }) {
  return <FieldHint>{from ? <>{example}。初めはデータ設定の値です。</> : <>データ設定にまだ値がありません。{example}。<a href="/setup" target="_blank" rel="noopener">データ設定（新しいタブ）</a>で決めると、次から初めに入ります。ここに入れた値は消えません。</>}</FieldHint>;
}
