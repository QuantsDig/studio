import { useT } from "./i18n";
import { Link } from "./nav";

/** A path no screen answers (the heading was the English 「Not Found」 with no way back). */
export function NotFoundPage() {
  const t = useT();
  return <section className="state">
    <h1>{t("notfound.title")}</h1>
    <p>{t("notfound.body")}<Link href="/">{t("notfound.home")}</Link></p>
  </section>;
}
