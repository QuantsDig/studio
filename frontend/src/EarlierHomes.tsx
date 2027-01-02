// Why the data may be in a new place (runtime.md 1.5): the desktop app found more than one folder of an earlier name with a home in it, could not tell
// which is its own, and started with a home of its own, so the earlier data may look gone. Said as facts in the data settings, with the folders' names
// (not their paths); nothing is chosen, moved or deleted by the screen or by the app. Shown only when the Service says so (it answers `[]` otherwise).
import { useEffect, useState } from "react";
import { earlierHomesApi } from "./api";
import { t } from "./i18n";
import { isPublicDemo } from "./publicDemo";

/** The names the Service gave (only what looks like a folder name: the Service has filtered them, and this drops anything else). */
export const namesOf = (v: unknown): string[] =>
  Array.isArray((v as { undecided?: unknown } | null)?.undecided)
    ? (v as { undecided: unknown[] }).undecided.filter((n): n is string => typeof n === "string" && /^[A-Za-z0-9._-]{1,100}$/.test(n)).slice(0, 20)
    : [];

/** The app's own data folder (the identifier of desktop/src-tauri/tauri.conf.json) and the note in it that keeps this being said (`SEVERAL_NOTE` of home.rs). */
export const OWN_FOLDER = "io.github.quantsdig.studio";
export const NOTE_FILE = "several-homes.txt";

export default function EarlierHomes() {
  const [names, setNames] = useState<string[]>([]);
  useEffect(() => {
    // The public demo has no desktop app behind it; an older Service has no such API (404): both are "nothing to say".
    if (isPublicDemo()) return;
    let live = true;
    earlierHomesApi.get().then(r => { if (live) setNames(namesOf(r)); }, () => {});
    return () => { live = false; };
  }, []);
  if (names.length < 2) return null;
  return <section className="setup-basics" id="setup-earlier-homes" role="status" aria-label={t("ehome.title")}>
    <div>
      <span>{t("ehome.title")}</span>
      <small className="muted">{t("ehome.body", { n: String(names.length) })}</small>
      <ul className="muted">{names.map(n => <li key={n}><code>{n}</code></li>)}</ul>
      <small className="muted">{t("ehome.facts")}</small>
      <small className="muted">{t("ehome.end", { own: OWN_FOLDER, note: NOTE_FILE })}</small>
    </div>
  </section>;
}
