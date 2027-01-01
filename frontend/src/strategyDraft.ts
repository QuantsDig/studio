/** The drafts of the Strategy editor (an edit not saved yet, one per version edited and one for a new Strategy) live in this browser's storage under this prefix. */
export const DRAFT_KEY = "qrp.strategy.draft.";

/** The keys of the drafts kept in this browser; none when storage is blocked. */
export function draftKeys(): string[] {
  try {
    const keys: string[] = [];
    for (let i = 0; i < window.localStorage.length; i++) {
      const key = window.localStorage.key(i);
      if (key?.startsWith(DRAFT_KEY)) keys.push(key);
    }
    return keys;
  } catch { return []; }
}

/** Removes the drafts, and nothing else of the browser's storage (the language, the menu's look and the like stay). Returns how many were removed. */
export function clearDrafts(): number {
  const keys = draftKeys();
  try { for (const key of keys) window.localStorage.removeItem(key); } catch { /* storage blocked: nothing was kept to remove */ }
  return keys.length;
}
