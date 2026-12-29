import { SHORT_NAME } from "./brand";
import type { Snapshot } from "./api";
import { Link } from "./nav";
import { fxOnly, useDataKinds } from "./unlocks";
import { keyOf, t, useT } from "./i18n";

/** What the home knows of each step, as facts: `undefined` is "not read", which is not 0. */
export type HomeFacts = {
  strategies?: number;
  versions?: number;
  operations?: number;
  accounts?: number;
};

/** Said where the data would be: it is here, encrypted, and the key that opens it is not (docs/spec/data.md §4.14). */
export const keyMissingText = () => t("home.keyMissing");

/** What the second step says of the data: the facts of the fetch, not a verdict. */
function fetchState(snapshot: Snapshot): string {
  const fetching = snapshot.tasks.some(t => t.source === "jquants" && (t.state === "QUEUED" || t.state === "RUNNING"));
  if (fetching) return t("home.fetch.running");
  if (snapshot.data_plane_format_outdated) return t("home.fetch.outdated");
  if (snapshot.data_key_missing) return keyMissingText();
  const coverage = snapshot.jquants.coverage;
  if (coverage) return t("home.fetch.covered", { range: t("task.range", { from: coverage.first, to: coverage.last }) });
  return t("home.fetch.none");
}

const count = (n: number | undefined) => n === undefined ? t("home.count.unread") : n === 0 ? t("home.count.none") : t("home.count.n", { n });

/** The first step not yet taken, as one line; nothing when each is taken or not known. A step whose fact was not read is not claimed. */
function nextStep(snapshot: Snapshot, facts: HomeFacts, accountsShown: boolean) {
  const fx = fxOnly(snapshot);
  if (snapshot.data_plane_format_outdated) return null; // the notice at the top says it
  if (!snapshot.jquants.coverage && !fx) return null; // the data settings notice above says it
  if (facts.strategies === 0) return <>{t("home.next.create")}<Link href="/strategies/new">{t("home.next.createLink")}</Link></>;
  // 運用 is a Japanese-stock screen, not in the menu without Japanese daily bars. The practice is taken out for now (2026-12-24, 旧Issue 1665).
  if (!fx && facts.strategies !== undefined && facts.operations === 0) return <>{t("home.next.deploy")}<Link href="/strategies">{t("home.next.openStrategies")}</Link></>;
  // With an operation and no account, the next thing to see is the report of tomorrow's orders; the account
  // stays the step after it.
  if (!fx && (facts.operations ?? 0) > 0 && facts.accounts === 0) return <>{t("home.next.report")}<Link href="/report">{t("home.next.openReport")}</Link>{accountsShown
    ? <> {"\u30fb"} <Link href="/accounts">{t("home.next.connectLink")}</Link></> : <> {"\u30fb"} <Link href="/setup#setup-providers">{t("home.next.approveReader")}</Link></>}</>;
  // The 口座 screen is not in the menu until a provider that reads accounts is approved (unlocks.ts): the step says so.
  if (facts.accounts === 0) return accountsShown ? <>{t("home.next.account")}<Link href="/accounts">{t("home.next.openAccounts")}</Link></>
    : <>{t("home.next.accountHow")}<Link href="/setup#setup-providers">{t("home.next.openProviders")}</Link></>;
  return null;
}

function Steps({ snapshot, facts, accountsShown }: { snapshot: Snapshot; facts: HomeFacts; accountsShown: boolean }) {
  const fx = fxOnly(snapshot);
  return <ol>
    <li>
      <strong>{t("home.s1.title")}</strong>
      <p>{t("home.s1.about")}</p>
      <p>{t("home.state")}{t(snapshot.demo ? keyOf("home.s1.demo") : keyOf("home.s1.real"))}{snapshot.demo && <>
        <Link href="/strategies/new/sample">{t("home.s1.open")}</Link></>}</p>
    </li>
    <li>
      <strong>{t("home.s2.title")}</strong>
      <p>{t("home.s2.about")}</p>
      <p>{t("home.state")}{t("home.s2.jp")}{fetchState(snapshot)}{snapshot.data_kinds?.fx ? t("home.s2.fxBars") : ""}{t("home.join")}<Link href="/setup">{t("home.s2.open")}</Link></p>
    </li>
    <li>
      <strong>{t("home.s3.title")}</strong>
      <p>{t("home.s3.about")}</p>
      <p>{t("home.state")}{t("home.s3.state", { count: count(facts.strategies) })}{t("home.join")}<Link href="/strategies/new">{t("home.next.createLink")}</Link></p>
    </li>
    <li>
      <strong>{t("home.s4.title")}</strong>
      <p>{t("home.s4.about")}</p>
      <p>{t("home.state")}{t("home.s4.state", { count: count(facts.versions) })}{t("home.join")}<Link href="/strategies">{t("home.next.openStrategies")}</Link></p>
    </li>
    <li>
      <strong>{t("home.s5.title")}</strong>
      <p>{t("home.s5.about")}</p>
      <p>{t("home.state")}{fx ? <>{t("home.s5.fx")}</>
        : <>{t("home.s5.state", { count: count(facts.operations) })}{t("home.join")}<Link href="/operations">{t("home.s5.open")}</Link></>}</p>
    </li>
    <li>
      <strong>{t("home.s6.title")}</strong>
      <p>{t("home.s6.about", { name: SHORT_NAME })}</p>
      <p>{t("home.state")}{t("home.s6.state", { count: count(facts.accounts) })}{t("home.join")}{accountsShown ? <Link href="/accounts">{t("home.next.openAccounts")}</Link>
        : <>{t("home.s6.locked")}<Link href="/setup#setup-providers">{t("home.next.openProviders")}</Link></>}</p>
    </li>
  </ol>;
}

/**
 * The steps from the install to the daily use, on the home (点検 2026-11-13, user;
 * 3 steps stopped at writing the Strategy). Each step says what it is in a line and the state it is in as a fact (a count, a
 * period); it decides nothing. The demo shows the six steps open; real data shows one line, the first step not taken yet, with the six folded
 * under it, and nothing once each is taken. The home will become a dashboard: this part stands alone so that it can go when the dashboard comes.
 */
export function HomeGuide({ snapshot, facts }: { snapshot: Snapshot; facts: HomeFacts }) {
  const accountsShown = useDataKinds().accounts;
  useT();
  if (snapshot.demo) {
    return <section className="home-guide" aria-labelledby="home-guide-heading">
      <h2 id="home-guide-heading">{t("home.six")}</h2>
      <Steps snapshot={snapshot} facts={facts} accountsShown={accountsShown} />
    </section>;
  }
  const next = nextStep(snapshot, facts, accountsShown);
  if (!next) return null;
  return <section className="home-guide" aria-labelledby="home-guide-heading">
    <h2 id="home-guide-heading">{t("home.next")}</h2>
    <p>{next}</p>
    <details>
      <summary>{t("home.six")}</summary>
      <Steps snapshot={snapshot} facts={facts} accountsShown={accountsShown} />
    </details>
  </section>;
}
