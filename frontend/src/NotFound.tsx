import { keyOf, useT } from "./i18n";
import { tn } from "./i18n/nodes";
import { usePublicDemo } from "./publicDemo";
import { Link } from "./nav";

/** A path no screen answers (the heading was the English 「Not Found」 with no way back). */
export function NotFoundPage() {
  const t = useT();
  return <section className="state">
    <h1>{t("notfound.title")}</h1>
    <p>{t("notfound.body")}<Link href="/">{t("notfound.home")}</Link></p>
  </section>;
}

/** The address of the removed 移動平均を試す (/try): old links and bookmarks say where the same trial is now. */
export function TryRemoved() {
  const t = useT();
  // The public demo's new Strategy starts from the DIG/JPY example; the usual one offers it as a button, when the pair is shown.
  const demo = usePublicDemo();
  return <section className="state">
    <h1>{t("try.gone.title")}</h1>
    <p>{tn(demo ? keyOf("try.gone.bodyDemo") : keyOf("try.gone.body"), { link: <Link href="/strategies/new">{t("try.gone.link")}</Link> })}</p>
    <p><Link href="/">{t("notfound.home")}</Link></p>
  </section>;
}
