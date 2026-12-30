import { ConsentScreen, LegalPage } from "./Legal";
import { OutdatedNotice } from "./OutdatedNotice";
import { NotFoundPage } from "./NotFound";
import { PRODUCT_NAME, SHORT_NAME } from "./brand";
import { NotAdvice } from "./NotAdvice";
import { Suspense, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { setTheme, useThemeChoice, type ThemeChoice } from "./theme";
import { setHistoryScope } from "./previewHistory";
import { lazyScreen } from "./lazyScreen";
import { ScreenHelp } from "./ScreenHelp";
import { WebMcpNotice } from "./WebMcpNotice";
import { ApiError, accountApi, cryptoApi, fxViewApi, operationApi, providerApi, setupApi, strategyApi, consentApi, type Consent, type Snapshot } from "./api";
import { ALL_OPEN, dataKindsOf, fxOnly, LOCKED_SCREENS, setDataKinds, shown, type DataKinds } from "./unlocks";
import { providerCounts } from "./Providers";
import { HomeGuide, type HomeFacts } from "./HomeGuide";
import { Link, Link as NavLink } from "./nav";
import { keyOf, t, useT, type MessageKey } from "./i18n";
import { tn } from "./i18n/nodes";
import { ShowcaseContext, SyntheticContext } from "./showcase";
import { setSyntheticData } from "./screenBridge";
import { rememberedMenu, rememberMenu } from "./menuMemory";
import { ImportantNotice, UpdateBadge } from "./Updates";
import { PAGE_SAYS_PUBLIC_DEMO, setPublicDemo as setPublicDemoNow } from "./publicDemo";
import { shutFeatures } from "./shutFeatures";
import { useNewBuild } from "./newBuild";
import "./styles.css";
import { docsHref, docsTitle } from "./handbookWeb";

/**
 * The screens, each loaded when it is first opened (Chrome DevTools で測った 2026-12-13: one file of 1.5 MB for every screen, and on a
 * slow line and a slow machine the first screen came after 2.6〜3.2 s, nearly all of it that file). The shell, the menu and the home
 * come with the first file; a screen's own file is fetched on the move to it (lazyScreen.ts).
 */
const Setup = lazyScreen(() => import("./Setup"));
const Strategies = lazyScreen(() => import("./Strategies"));
const Operations = lazyScreen(() => import("./Operations"));
const Parts = lazyScreen(() => import("./Parts"));
const LiveReport = lazyScreen(() => import("./LiveReport"));
const Compare = lazyScreen(() => import("./Compare").then(m => ({ default: m.Compare })));
const Practices = lazyScreen(() => import("./Practices"));
const Accounts = lazyScreen(() => import("./Accounts"));
const FxView = lazyScreen(() => import("./FxView"));
const CryptoView = lazyScreen(() => import("./CryptoView"));
const Rules = lazyScreen(() => import("./Rules"));
const Features = lazyScreen(() => import("./Features"));
const QqlResult = lazyScreen(() => import("./QqlResult"));
const Bench = lazyScreen(() => import("./Bench"));
const DemoTry = lazyScreen(() => import("./DemoTry"));

/** The screen of an address (the same choice as `Screens` draws). */
const SCREENS: [string, { preload: () => void }][] = [
  ["/setup", Setup], ["/strategies", Strategies], ["/operations", Operations], ["/parts", Parts], ["/report", LiveReport],
  ["/compare", Compare], ["/practices", Practices], ["/accounts", Accounts], ["/fx", FxView], ["/crypto", CryptoView], ["/rules", Rules],
  ["/features", Features], ["/qql/", QqlResult], ["/bench", Bench], ["/try", DemoTry],
];

/**
 * The file of the screen opened by its address is fetched at once (main.tsx, before the first draw), beside the Service's first
 * answers: the shell waits for them (whether the data is synthetic) before it draws the screen, and the screen's file would otherwise
 * only be asked for then.
 */
export function preloadScreen(path: string) {
  SCREENS.find(([p]) => path === p || path.startsWith(p.endsWith("/") ? p : `${p}/`))?.[1].preload();
}

/**
 * The other screens' files, fetched while nothing else is going on a while after the page has loaded (not to compete with the first
 * screen's own reads on a slow line): a move in the menu then waits for nothing.
 */
export function preloadScreensWhenIdle() {
  const all = () => { for (const [, screen] of SCREENS) screen.preload(); };
  const idle = () => (typeof requestIdleCallback === "function" ? requestIdleCallback(all, { timeout: 5000 }) : setTimeout(all, 1000));
  if (document.readyState === "complete") setTimeout(idle, 3000);
  else addEventListener("load", () => setTimeout(idle, 3000), { once: true });
}

/** How often the screen looks whether the fetch has ended the demo. */
const DEMO_POLL_MS = 10_000;
/** The wait before looking again when the look failed and it is still unknown whether the data is synthetic. */
const DEMO_RETRY_MS = 3_000;

/** How long a first opening waits for the screens the data opens before it draws the screens anyway. */
const KINDS_WAIT_MS = 2500;
/** While an approved provider is not connected yet: the providers read again after this, at most this many times in all. */
const KINDS_AGAIN_MS = 5000;
const KINDS_AGAIN_MOST = 6;

/** The Service serves a newer screen than this tab runs (newBuild.ts): the next move loads it, or now with the button. */
function NewBuildNotice() {
  const newBuild = useNewBuild();
  useT();
  if (!newBuild) return null;
  return <p className="demo-notice" role="status"><strong>{t("shell.newBuild.title")}</strong>{t("shell.newBuild.body")}<button type="button" onClick={() => location.reload()}>{t("shell.newBuild.reload")}</button></p>;
}

function DemoNotice({ demo, switched, showcase }: { demo: boolean; switched: boolean; showcase: boolean }) {
  useT();
  const setup = <Link href="/setup">{t("shell.nav.setup")}</Link>;
  if (showcase) return <p className="demo-notice" role="note"><strong>{t("shell.showcase.title")}</strong>{t("shell.showcase.body")}</p>;
  if (demo) return <p className="demo-notice" role="note"><strong>{t("shell.demo.title")}</strong>{tn("shell.demo.body", { link: setup })}</p>;
  if (switched) return <p className="demo-notice" role="status"><strong>{t("shell.switched.title")}</strong>{tn("shell.switched.body", { link: setup })}</p>;
  return null;
}

/**
 * The menu. The data settings come first while the data is synthetic (or not known to be real), where the work starts; once the data is
 * real they are set once and rarely opened, so they go last, under 設定 (user 2026-11-23).
 * A provider that needs a look marks them with the word 要確認 wherever they are.
 */
function Shell({ real = false, attention = 0, path = "", unknown = false, kinds = ALL_OPEN, publicDemo = false, stocks = false, children }: { real?: boolean; attention?: number; path?: string; unknown?: boolean; kinds?: DataKinds; publicDemo?: boolean; /** The public demo holds synthetic stocks. */ stocks?: boolean; children: ReactNode }) {
  const at = (href: string) => path === href || path.startsWith(`${href}/`);
  // A screen whose data has not come in is not in the menu (unlocks.ts); the data settings list it with what brings it.
  // A function, not a component: a component made anew at each draw would put new links in the menu at every draw of the screen.
  // The public demo shows the same menu, less the screens it does not open (PUBLIC_DEMO_SCREENS): no menu made for it (オーナー 2026-12-22:
  // 「なるべくなら合成データだけ作って後はそのままが良い」).
  const link = (href: string, children: ReactNode) => shown(kinds, href) && (!publicDemo || publicDemoOpens(href, stocks)) ? <NavLink href={href} current={at(href)}>{children}</NavLink> : null;
  // A group of the menu, left out when none of its links is shown.
  const group = (label: string, ...links: ReactNode[]) => links.some(Boolean) ? <div className="nav-group" role="group" aria-label={label}><span className="nav-label" aria-hidden="true">{label}</span>{links}</div> : null;
  const setup = link("/setup", <>{t("shell.nav.setup")}{attention > 0 && <small className="nav-badge">{t("shell.nav.check")}</small>}</>);
  // On a phone the menu is folded behind one button (a sideways strip showed 3 of 13 links); a choice or Escape folds it.
  useT();
  const [open, setOpen] = useState(false);
  useEffect(() => { setOpen(false); }, [path]);
  useEffect(() => {
    if (!open) return;
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") setOpen(false); };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [open]);
  return <>
    <a className="skip-link" href="#main-content">{t("shell.nav.skip")}</a>
    {/* Not known yet on a first opening (menuMemory.ts): the header keeps its room but is not shown, so it appears once, in place
        */}
    <header className={open ? "nav-open" : undefined} style={unknown ? { visibility: "hidden" } : undefined}>
      <NavLink href="/" className="brand"><img src="/qrp-mark.svg" alt="" width="28" height="28" />{SHORT_NAME}</NavLink>
      <nav id="main-nav" aria-label={t("shell.nav.label")} onClick={e => { if ((e.target as Element).closest("a")) setOpen(false); }}>
        {!real && group(t("shell.nav.start"), setup)}
        {group(t("shell.nav.make"), link("/strategies", <>{t("shell.nav.strategy")}</>), link("/features", <>{t("shell.nav.features")}</>), link("/parts", <>{t("shell.nav.parts")}</>))}
        {group(t("shell.nav.run"), link("/operations", <>{t("shell.nav.operations")}</>), link("/report", <>{t("shell.nav.report")}</>))}
        {group(t("shell.nav.see"), link("/fx", <>{t("shell.nav.fx")}</>), link("/crypto", <>{t("shell.nav.crypto")}</>))}
        {group(t("shell.nav.connect"), link("/accounts", <>{t("shell.nav.accounts")}</>))}
        <div className="nav-group" role="group" aria-label={t("shell.nav.read")}><span className="nav-label" aria-hidden="true">{t("shell.nav.read")}</span>{link("/rules", <>{t("shell.nav.rules")}</>)}<a href={docsHref("index")} target="_blank" rel="noopener" title={docsTitle()}>{t("shell.nav.handbook")}</a><a href={docsHref("12-glossary")} target="_blank" rel="noopener" title={docsTitle()}>{t("shell.nav.glossary")}</a></div>
        {group(t("shell.nav.settings"), real && setup, link("/bench", <>{t("shell.nav.bench")}</>))}
      </nav>
      {!publicDemo && <UpdateBadge />}
      <ThemePick />
      <button type="button" className="secondary nav-toggle" aria-expanded={open} aria-controls="main-nav" onClick={() => setOpen(o => !o)}>
        <svg aria-hidden="true" viewBox="0 0 20 20" width="18" height="18" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round">
          {open ? <path d="M5 5l10 10M15 5L5 15" /> : <path d="M3 5h14M3 10h14M3 15h14" />}</svg>
        {open ? t("modal.close") : t("shell.nav.menu")}</button>
    </header>
    <main id="main-content" tabIndex={-1}>{children}</main>
  </>;
}

/**
 * The colours of the screen, one small button at the right of the header that goes 自動 → ライト → ダーク (自動 follows the OS; where
 * it starts). Kept on this device. A button and not a select: the menu fills the header's line.
 */
const THEMES: { c: ThemeChoice; name: MessageKey }[] = [
  { c: "system", name: keyOf("shell.theme.system") }, { c: "light", name: keyOf("shell.theme.light") }, { c: "dark", name: keyOf("shell.theme.dark") },
];
/**
 * The mark of the theme drawn, not a character: the half-filled circle (◐) of 自動 drew as a small cut half circle on an iPhone
 * the font's glyph being narrow. A circle half filled, a sun, a moon, in the button's own colour.
 */
function ThemeIcon({ c }: { c: ThemeChoice }) {
  return <svg aria-hidden="true" viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round">
    {c === "system" ? <><circle cx="10" cy="10" r="7" /><path d="M10 3a7 7 0 0 0 0 14Z" fill="currentColor" stroke="none" /></>
      : c === "light" ? <><circle cx="10" cy="10" r="3.5" />{[0, 45, 90, 135, 180, 225, 270, 315].map(a => {
        const r = (a * Math.PI) / 180;
        return <line key={a} x1={10 + 6 * Math.cos(r)} y1={10 + 6 * Math.sin(r)} x2={10 + 8 * Math.cos(r)} y2={10 + 8 * Math.sin(r)} />;
      })}</>
      : <path d="M15.5 12.5A6.5 6.5 0 0 1 7.5 4.5a6.5 6.5 0 1 0 8 8Z" fill="currentColor" stroke="none" />}
  </svg>;
}
function ThemePick() {
  const theme = useThemeChoice();
  useT();
  const k = THEMES.findIndex(x => x.c === theme), next = THEMES[(k + 1) % THEMES.length];
  const names = { name: t(THEMES[k].name), next: t(next.name) };
  return <button type="button" className="secondary theme-pick" aria-label={t("shell.theme.label", names)}
    title={t("shell.theme.title", names)} onClick={() => setTheme(next.c)}>
    <ThemeIcon c={THEMES[k].c} />
  </button>;
}

/** What the data settings still lack before Strategies and Features can use real data: the
 *  J-Quants daily bars (none fetched yet) and the Settings of population checks. */
export function setupMissing(snapshot: Snapshot): string[] {
  const missing: string[] = [];
  // A person who uses only currencies (real currency bars, no Japanese daily bars) is not told to fetch the Japanese ones.
  if (fxOnly(snapshot)) return missing;
  // Data of the previous format is not missing: the notice at the top moves it.
  if (snapshot.data_plane_format_outdated) return missing;
  if (!snapshot.jquants.coverage) {
    const fetching = snapshot.tasks.some(t => t.source === "jquants" && (t.state === "QUEUED" || t.state === "RUNNING"));
    // Data is held, encrypted, and its key is not on this machine: "not fetched yet" would be untrue (Windows の確認表 行16).
    missing.push(t(fetching ? keyOf("shell.missing.fetching") : snapshot.data_key_missing ? keyOf("shell.missing.keyMissing") : keyOf("shell.missing.none")));
  }
  if (!snapshot.settings) missing.push(t("shell.missing.settings"));
  return missing;
}

/** Points to the data settings while the setup is incomplete, and gives the first steps right after the install
 *  (the demo, or no Strategy yet). Shows nothing when the setup is complete or the state cannot be read (the
 *  Service is down: the other screens say so). */
function SetupNotice({ settled }: { settled: () => void }) {
  useT();
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [facts, setFacts] = useState<HomeFacts>({});
  useEffect(() => {
    let live = true;
    // The home's entrances wait (hidden, in place) until the notice above them knows its size: it came in late and pushed them down.
    let left = 4;
    const one = () => { left -= 1; if (left === 0 && live) settled(); };
    // Each fact is read on its own: one that cannot be read stays unknown (not 0) and the step says so.
    const know = (patch: (v: unknown) => HomeFacts) => (v: unknown) => { if (live) setFacts(f => ({ ...f, ...patch(v) })); };
    const done = <T,>(p: Promise<T>) => { p.finally(one).catch(() => {}); return p; };
    const size = (v: unknown, key: string) => { const list = (v as Record<string, unknown> | undefined)?.[key]; return Array.isArray(list) ? list : undefined; };
    done(setupApi.snapshot()).then(v => { if (live) setSnapshot(v); }, () => {});
    done(strategyApi.list()).then(know(v => { const list = size(v, "strategies") as { versions?: unknown[] }[] | undefined; return list ? { strategies: list.length, versions: list.reduce((n, x) => n + (Array.isArray(x.versions) ? x.versions.length : 0), 0) } : {}; }), () => {});
    done(operationApi.list()).then(know(v => ({ operations: size(v, "operations")?.length })), () => {});
    done(accountApi.list()).then(know(v => ({ accounts: size(v, "accounts")?.length })), () => {});
    return () => { live = false; };
  }, [settled]);
  if (!snapshot) return null;
  // The demo has its own steps (the fetch is the second one): the "no daily bars" line would contradict the demo that is running.
  const guide = <HomeGuide snapshot={snapshot} facts={facts} />;
  if (snapshot.demo) return guide;
  const missing = setupMissing(snapshot);
  return <>
    {missing.length > 0 && <section className="home-setup" aria-labelledby="home-setup-heading">
      <h2 id="home-setup-heading">{t("shell.setup.title")}</h2>
      <ul>{missing.map(item => <li key={item}>{item}</li>)}</ul>
      <p>{tn("shell.setup.body", { link: <Link href="/setup">{t("shell.nav.setup")}</Link> })}</p>
    </section>}
    {guide}
  </>;
}

const HOME_WAIT_MS = 1500;

/** The home holds the entrances to the Strategy and Feature lists, and points to the data
 *  settings while the setup is incomplete. */
/**
 * The public demo (runtime.md 1.6.3): the Service answers only the calls of its table (the currency screen, a trial of the currency
 * rules, the Strategies saved and bound), so the menu and the home offer only the screens made of those, and any other address says
 * so instead of opening a screen whose reads are refused (403 PUBLIC_DEMO_NOT_ALLOWED).
 */
export const PUBLIC_DEMO_SCREENS = ["/", "/try", "/fx", "/strategies", "/compare", "/rules", "/legal"];
/**
 * Opened too when the public demo holds the synthetic stocks (it then answers `demo: true` beside `public_demo`): the analysis
 * indicators, read, checked and tried on those stocks, not saved. 部品 stays out: the demo has none to list.
 */
export const PUBLIC_DEMO_STOCK_SCREENS = ["/features"];
const opens = (list: string[], path: string) => list.some(p => path === p || (p !== "/" && path.startsWith(`${p}/`)));
export const publicDemoOpens = (path: string, stocks = false) => opens(PUBLIC_DEMO_SCREENS, path) || (stocks && opens(PUBLIC_DEMO_STOCK_SCREENS, path));



/**
 * The public demo opens on this same home (オーナー 2026-12-22: no screen made for the demo), with one line that it is the demo, without the
 * steps of the data settings (they ask for keys the demo has no place for, and read what it refuses), and with the entrances it opens.
 */
function HomePage({ kinds, publicDemo = false, stocks = false }: { kinds: DataKinds; publicDemo?: boolean; stocks?: boolean }) {
  useT();
  const [ready, setReady] = useState(false);
  const settled = useCallback(() => setReady(true), []);
  // A Service slow to answer does not keep the entrances hidden for long.
  useEffect(() => { const t = setTimeout(settled, HOME_WAIT_MS); return () => clearTimeout(t); }, [settled]);
  // 移動平均を試す is offered while the made-up pair DIG/JPY is on (its page says how to switch it on, when opened by its address).
  const [madeUp, setMadeUp] = useState(false);
  useEffect(() => { let live = true; setupApi.snapshot().then(s => { if (live) setMadeUp(s.fx_synthetic?.on === true); }, () => {}); return () => { live = false; }; }, []);
  useEffect(() => { if (publicDemo) settled(); }, [publicDemo, settled]);
  const entry = (href: string) => shown(kinds, href) && (!publicDemo || publicDemoOpens(href, stocks));
  return <div className="home-page">
    <h1>{PRODUCT_NAME}</h1>
    <p>{t("shell.home.lead")}</p>
    <NotAdvice className="muted home-not-advice" />
    {publicDemo ? (stocks
      ? <p className="demo-notice" role="note">{t("shell.home.demoStocks")}</p>
      : <p className="demo-notice" role="note">{t("shell.home.demoFx")}</p>)
      : <SetupNotice settled={settled} />}
    <ul className="home-links" aria-label={t("shell.home.entrances")} style={ready ? undefined : { visibility: "hidden" }}>
      <li><Link href="/strategies">{t("shell.home.strategies")}</Link><span className="muted">{publicDemo ? t("shell.home.strategiesNoteDemo") : t("shell.home.strategiesNote")}</span></li>
      {entry("/features") && <li><Link href="/features">{t("shell.home.features")}</Link><span className="muted">{t("shell.home.featuresNote")}</span></li>}
      {entry("/parts") && <li><Link href="/parts">{t("shell.home.parts")}</Link><span className="muted">{t("shell.home.partsNote")}</span></li>}
      {entry("/operations") && <li><Link href="/operations">{t("shell.home.operations")}</Link><span className="muted">{t("shell.home.operationsNote")}</span></li>}
      {entry("/fx") && <li><Link href="/fx">{t("shell.nav.fx")}</Link><span className="muted">{t("shell.home.fxNote")}</span></li>}
      {entry("/crypto") && <li><Link href="/crypto">{t("shell.nav.crypto")}</Link><span className="muted">{t("shell.home.cryptoNote")}</span></li>}
      {entry("/report") && <li><Link href="/report">{t("shell.nav.report")}</Link><span className="muted">{t("shell.home.reportNote")}</span></li>}
      {entry("/accounts") && <li><Link href="/accounts">{t("shell.nav.accounts")}</Link><span className="muted">{t("shell.home.accountsNote", { name: SHORT_NAME })}</span></li>}
      {madeUp && !publicDemo && <li><Link href="/try">{t("shell.home.try")}</Link><span className="muted">{t("shell.home.tryNote")}</span></li>}
      <li><Link href="/rules">{t("shell.nav.rules")}</Link><span className="muted">{t("shell.home.rulesNote")}</span></li>
    </ul>
  </div>;
}


/**
 * The tab's title names the screen (every screen was 「Quants Dig Studio」, so tabs and the history could not be told
 * apart). The screen's name is the menu's word; a Strategy's or an operation's own name is not read, so the title is there at once.
 */
export function titleOf(path: string): string {
  const screens: [string, MessageKey][] = [
    ["/setup", keyOf("shell.nav.setup")], ["/strategies/new", keyOf("shell.title.newStrategy")], ["/strategies", keyOf("shell.nav.strategy")], ["/operations/new", keyOf("shell.title.newOperation")], ["/operations", keyOf("shell.nav.operations")],
    ["/parts", keyOf("shell.nav.parts")], ["/report", keyOf("shell.nav.report")], ["/compare", keyOf("shell.title.compare")], ["/practices", keyOf("shell.title.practices")], ["/accounts", keyOf("shell.nav.accounts")], ["/fx", keyOf("shell.nav.fx")], ["/crypto", keyOf("shell.nav.crypto")],
    ["/rules", keyOf("shell.nav.rules")], ["/legal", keyOf("shell.title.legal")], ["/features", keyOf("shell.nav.features")], ["/qql/", keyOf("shell.title.qql")], ["/bench", keyOf("shell.nav.bench")], ["/try", keyOf("shell.home.try")],
  ];
  const hit = screens.find(([p]) => path === p || path.startsWith(p.endsWith("/") ? p : `${p}/`));
  return hit ? `${t(hit[1])} — ${PRODUCT_NAME}` : PRODUCT_NAME;
}

/**
 * The terms and the data handling (runtime.md 1.10): the Service stops nothing for the consent (since 2026-12-13 the consent is
 * taken by the Windows installer) and `needed` is always false, so the consent screen below is shown only if a Service says
 * `needed`. The screens start reading at once beside the question (nothing they read writes), so nothing waits; a Service
 * without the documents (404) or one that cannot be reached goes on to the screens, which say so. Once agreed, the screens
 * are mounted again and read everything anew.
 */
export default function App() {
  const [consent, setConsent] = useState<Consent | null>();
  useEffect(() => {
    let live = true;
    consentApi.get().then(c => { if (live) setConsent(c); }, () => { if (live) setConsent(null); });
    return () => { live = false; };
  }, []);
  if (consent?.needed === true && Array.isArray(consent.documents)) return <main id="main-content" className="consent-main" tabIndex={-1}><ConsentScreen consent={consent} agreed={setConsent} /></main>;
  return <Screens />;
}

function Screens() {
  useT();
  const [path, setPath] = useState(location.pathname);
  useEffect(() => {
    const onPop = () => setPath(location.pathname);
    addEventListener("popstate", onPop);
    return () => removeEventListener("popstate", onPop);
  }, []);
  // Until the Service answers, the menu is drawn as it was the last time on this device (menuMemory.ts).
  const [menu] = useState(rememberedMenu);
  // Undefined until known: the Strategy screen opens its history by this (strategy.md §6). The
  // pages are mounted again at the switch, so nothing of the demo carries over on screen.
  const [demo, setDemo] = useState<boolean>();
  const [switched, setSwitched] = useState(false);
  const [showcase, setShowcase] = useState(false);
  // The data is of the previous format (an update from an earlier build): told on every screen with the button that moves it (OutdatedNotice.tsx).
  const [outdated, setOutdated] = useState(false);
  // Counted up when the data was moved: the screen is drawn again and reads it anew.
  const [generation, setGeneration] = useState(0);
  // The public demo (runtime.md 1.6.3): the screens offered are only those its table serves.
  const [publicDemo, setPublicDemo] = useState(PAGE_SAYS_PUBLIC_DEMO);
  const [starting, setStarting] = useState(false);
  // A look failed and nothing is known yet: the screens say so instead of passing for real data.
  const [unreachable, setUnreachable] = useState(false);
  const lookNow = useRef(() => {});
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    // What the last answer said; real data (false) needs no further look.
    let known: boolean | undefined;
    const look = () => {
      return setupApi.snapshot().then(snapshot => {
      clearTimeout(timer);
      if (!live) return;
      const now = snapshot.demo === true;
      setUnreachable(false);
      setShowcase(snapshot.showcase === true);
      setPublicDemo(snapshot.public_demo === true);
      setStarting(false);
      const old = snapshot.data_plane_format_outdated === true;
      setOutdated(old);
      // The Japanese screens: on the demo, or with real daily bars held (unlocks.ts); a Service that does not say keeps them.
      // Data of the previous format holds what it held, unread until it is moved: its screens stay in the menu.
      const jp = snapshot.demo === true || old || snapshot.data_kinds?.jp_equity !== false;
      setKinds(k => k.jp === jp ? k : { ...k, jp });
      setDemo(before => {
        if (before && !now) setSwitched(true);
        return now;
      });
      known = now;
      // The install's demo is looked at again until the fetch ends it; the public demo stays the demo.
      if (now && snapshot.public_demo !== true) timer = setTimeout(() => void look(), DEMO_POLL_MS);
    }, e => {
      clearTimeout(timer);
      if (!live) return;
      // The public demo answers 503 PUBLIC_DEMO_STARTING while it makes the made-up pair's bars (runtime.md 1.6.3): it is the demo, starting.
      if (e instanceof ApiError && e.code === "PUBLIC_DEMO_STARTING") { setStarting(true); setPublicDemo(true); timer = setTimeout(() => void look(), DEMO_RETRY_MS); return; }
      // A failed look says nothing: keep what was known (nothing is not "real data") and look again.
      setUnreachable(true);
      if (known !== false) timer = setTimeout(() => void look(), known === undefined ? DEMO_RETRY_MS : DEMO_POLL_MS);
    });
    };
    lookNow.current = () => void look();
    void look();
    return () => { live = false; clearTimeout(timer); };
  }, []);
  // The providers that need a look, read on real data at each move (the mark on the data settings in the menu).
  const [attention, setAttention] = useState(menu?.attention ? 1 : 0);
  // The screens the data opens (unlocks.ts), read with the providers at each move: on synthetic data too, where a provider is first added.
  // A read that fails changes nothing (the menu keeps what it showed).
  const [kinds, setKinds] = useState<DataKinds>(menu?.kinds ?? ALL_OPEN);
  // The features this build keeps shut: their menu lines and ways in are not shown, and their screens say so when opened by address.
  const [shut, setShut] = useState<string[]>([]);
  useEffect(() => { let live = true; void shutFeatures().then(s => { if (live) setShut(s); }); return () => { live = false; }; }, []);
  const cryptoShut = shut.includes("crypto");
  // On a first opening the menu waits for these (drawn with every screen, then 為替・口座 hidden,
  // the menu went from two lines to one and the page moved, CLS 0.5〜0.68). A failed or slow read does not hold it back.
  const [kindsKnown, setKindsKnown] = useState(false);
  // The providers as last read; the mark is put from them once the data is known to be real.
  const [providerList, setProviderList] = useState<Parameters<typeof providerCounts>[0]>();
  // Read at once, beside the first look at the data (not after it: 計測 2026-12-13, one round trip less before the first screen), and
  // again at each move and when the data turns synthetic or back.
  const synthetic = demo === true;
  // A browser's AI (WebMCP) is told with every screen while the screens read the synthetic data of the install (not the pictures' data).
  setSyntheticData(synthetic && !showcase);
  // An approved provider not connected yet (its declaration not read) counts for 口座 and opens no market: read again a few times while
  // one is so, so the menu follows its declaration once it connects (配る版のペルソナ 2026-12-22: gmo-coin approved, 口座 shown).
  const [kindsAgain, setKindsAgain] = useState(0);
  useEffect(() => {
    let live = true;
    // The public demo has no providers and no crypto (both refused, 403): not asked.
    const providers = publicDemo ? Promise.resolve({ providers: [] } as Awaited<ReturnType<typeof providerApi.list>>) : providerApi.list();
    let again: ReturnType<typeof setTimeout> | undefined;
    providers.then(v => {
      if (!live) return;
      setProviderList(v.providers);
      if (kindsAgain < KINDS_AGAIN_MOST && v.providers.some(p => p.approval === "APPROVED" && !p.spec)) again = setTimeout(() => { if (live) setKindsAgain(n => n + 1); }, KINDS_AGAIN_MS);
    }, () => {});
    // The crypto symbols apart: a Service without them (404) leaves only the crypto screen shut, not the reading of the others.
    // A build that keeps crypto shut answers none of its calls (404 FEATURE_SHUT): not asked there, and its screen stays out of the menu.
    const crypto = publicDemo ? undefined : shutFeatures().then(s => s.includes("crypto") ? null : cryptoApi.symbols().catch(() => undefined));
    Promise.all([providers, fxViewApi.pairs(), crypto]).then(([v, p, c]) => {
      if (live) setKinds(k => { const now = dataKindsOf(v.providers, p.pairs, c ?? undefined); return { ...now, crypto: c !== null && now.crypto, jp: k.jp }; });
    }, () => {})
      // Known once any read has ended, also one a later read replaced (the menu waits for it only on a first opening).
      .finally(() => setKindsKnown(true));
    const late = setTimeout(() => { if (live) setKindsKnown(true); }, KINDS_WAIT_MS);
    return () => { live = false; clearTimeout(late); clearTimeout(again); };
  }, [synthetic, path, publicDemo, kindsAgain]);
  useEffect(() => { if (demo === false && providerList) setAttention(providerCounts(providerList).attention); }, [demo, providerList]);
  useEffect(() => { setDataKinds(kinds); }, [kinds]);
  useEffect(() => { setPublicDemoNow(publicDemo); }, [publicDemo]);
  // A move to another screen replaces the content under the focus; put the focus at the
  // start of the new content so a keyboard user continues from there (not from <body>).
  const first = useRef(true);
  useEffect(() => {
    if (first.current) { first.current = false; return; }
    document.getElementById("main-content")?.focus({ preventScroll: true });
  }, [path]);
  // What the menu shows now, kept for the next opening; only answers the Service gave (not the remembered ones while it is quiet).
  useEffect(() => {
    if (demo === undefined) return;
    rememberMenu({ real: demo === false, attention: demo === false && attention > 0, kinds });
  }, [demo, attention, kinds]);
  // /ai (the screen's AI, taken out 2026-12-19) is a page not found.
  useEffect(() => { document.title = titleOf(path); }, [path]);
  // On a first opening (nothing remembered), the screens wait for the screens the data opens: the menu is then drawn once, as it will stay.
  const waiting = (demo === undefined && !unreachable) || (!menu && !kindsKnown && !unreachable);
  if (starting) return <Shell publicDemo path={path}><p role="status">{t("shell.starting")}</p></Shell>;
  if (waiting) return <Shell real={menu?.real ?? demo === false} attention={attention} unknown={!menu} kinds={kinds} publicDemo={publicDemo} stocks={publicDemo && demo === true}><p role="status">{t("shell.loading")}</p></Shell>;
  // Still unknown after a failed look: the screens open (the Service may be down, and the data
  // settings are where to start it), with a warning that nothing says the data is real. The
  // Strategy screen waits: its history is kept apart for the demo and for real data.
  const unconfirmed = demo === undefined;
  if (!unconfirmed) setHistoryScope(demo);
  const stocks = publicDemo && demo === true;
  const page = publicDemo && !publicDemoOpens(path, stocks) ? <p className="demo-notice" role="note">{tn("shell.demoOnly", { product: PRODUCT_NAME, fx: <Link href="/fx">{t("shell.nav.fx")}</Link>, new: <Link href="/strategies/new">{t("shell.title.newStrategy")}</Link> })}</p>
    : path === "/" ? <HomePage kinds={kinds} publicDemo={publicDemo} stocks={stocks} />
    : path === "/setup" ? <Setup demoEnded={() => lookNow.current()} />
    : path === "/strategies" || path.startsWith("/strategies/") ? (unconfirmed ? <p role="status">{t("shell.unconfirmedStrategies")}</p> : <Strategies path={path} />)
    : path === "/operations" || path.startsWith("/operations/") ? <Operations path={path} />
    : path === "/parts" || path.startsWith("/parts/") ? <Parts path={path} />
    : path === "/report" ? <LiveReport />
    : path === "/compare" ? <Compare />
    : path === "/practices" || path.startsWith("/practices/") ? <Practices path={path} />
    : path === "/accounts" ? <Accounts />
    : path === "/fx" ? <FxView />
    : path === "/crypto" ? (cryptoShut ? <p className="demo-notice" role="note">{tn("shell.cryptoShut", { product: PRODUCT_NAME, fx: <Link href="/fx">{t("shell.nav.fx")}</Link>, strategy: <Link href="/strategies">{t("shell.nav.strategy")}</Link> })}</p> : <CryptoView />)
    : path === "/rules" ? <Rules />
    : path === "/legal" ? <LegalPage />
    : path === "/features" || path.startsWith("/features/") ? <Features path={path} />
    : path.startsWith("/qql/") ? <QqlResult path={path} />
    : path === "/bench" ? <Bench />
    : path === "/try" ? <DemoTry />
    : <NotFoundPage />;
  return <Shell real={demo === false} attention={attention} path={path} kinds={kinds} publicDemo={publicDemo} stocks={stocks}>
    {/* The public demo is synthetic too (`demo: true` beside `public_demo`, runtime.md 1.6.3), but has no data settings to switch to real data: its home says what it is. */}
    <DemoNotice demo={demo === true && !publicDemo} switched={switched} showcase={showcase} />
    {!showcase && !publicDemo && <ImportantNotice />}
    {!showcase && <NewBuildNotice />}
    {outdated && <OutdatedNotice moved={() => { setOutdated(false); setGeneration(g => g + 1); lookNow.current(); }} />}
    {unconfirmed && <p className="demo-notice" role="status"><strong>{t("shell.unconfirmed.title")}</strong>{t("shell.unconfirmed.body")}</p>}
    <ScreenHelp path={path} />
    {(() => {
      // A screen opened by its address while its data has not come in: it opens, and says why the menu has no link to it.
      // A screen this build keeps shut says so itself (above): no word of a provider that would bring it.
      const locked = LOCKED_SCREENS.find(l => (path === l.href || path.startsWith(`${l.href}/`)) && !kinds[l.kind] && !(l.kind === "crypto" && cryptoShut));
      return locked && <p className="demo-notice" role="note">{tn("shell.locked", { name: t(locked.name), brings: t(locked.brings), link: locked.kind === "jp" ? <Link href="/setup">{t("shell.nav.setup")}</Link> : <Link href="/setup#setup-providers">{t("shell.locked.providers")}</Link> })}</p>;
    })()}
    <ShowcaseContext.Provider value={showcase}><SyntheticContext.Provider value={synthetic && !showcase}>
      <div key={`${demo ? "demo" : "real"}-${generation}`} className={synthetic && !showcase ? "synthetic-data" : undefined}>
        <Suspense fallback={<p role="status">{t("shell.loading")}</p>}>{page}</Suspense></div>
    </SyntheticContext.Provider></ShowcaseContext.Provider>
    <WebMcpNotice />
  </Shell>;
}
