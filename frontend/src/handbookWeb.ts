import { t } from "./i18n";

/**
 * The handbook is read on the site (user 2026-12-11: point the handbook and the like to the web in a browser; online is fine), at one fixed
 * address with no version in it (user 2026-12-13: stop the per-version management, the handbooks multiply without end; fix the address):
 * https://quantsdig.com/docs/<page>.html always shows the latest handbook. The app keeps only the glossary page, which the 「?」 beside
 * a word reads in place (Term.tsx). The links open in the default browser (the desktop app gives an https page that asks for a new
 * window to it), so the handbook needs the network.
 */
export const DOCS = "https://quantsdig.com/docs/";

/** The address of a page of the handbook on the site, with a heading's anchor. */
export const docsHref = (page: string, anchor?: string) =>
  `${DOCS}${page}.html${anchor ? `#${encodeURIComponent(anchor)}` : ""}`;

/** What a link to the handbook says on hover: it opens the site, which needs the network. */
export const docsTitle = (): string => t("docs.title");
