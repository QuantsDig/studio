import { isPublicDemo } from "./publicDemo";
import { localeOf } from "./i18n/fmt";
// The data settings API of the Service (docs/spec/runtime.md §1.2). JSON over HTTP on the
// same origin; `npm run dev` forwards `/api` to a running Service.

/** `fred`: a task of the retired FRED source in the Queue (not fetched since 2026-10-25). */
export type Source = "jquants" | "boj" | "fred";
/** `LOCKED`: kept, but wrapped with a key this machine does not hold (a data folder brought from another PC): to be entered again. */
export type Credential = "CONFIGURED" | "MISSING" | "NOT_PRIVATE" | "LOCKED";
export type Failed = { ok: false; error: string; checked_at: string };
export type JquantsConnection = { ok: true; start: string; end: string; checked_at: string } | Failed;
export type BojConnection = { ok: true; latest: string; checked_at: string } | Failed;
export type TaskState = "QUEUED" | "RUNNING" | "COMPLETED" | "FAILED";
export type Task = {
  id: number;
  source: Source;
  from: string;
  to: string;
  state: TaskState;
  reason?: string;
  origin: "CONFIRM" | "DAILY" | "RESUME";
  /**
   * `rate_limit_wait`: while a request answered 429 waits to be sent again (J-Quants).
   * `narrowed`: the part of the period fetched when the J-Quants subscription's days made it
   * narrower; `gap`, the weekdays of the hole that stopped it (data.md §2.1).
   */
  progress: {
    done: number;
    total: number;
    rate_limit_wait?: { retry: number; retries: number; seconds: number };
    narrowed?: { from: string; to: string; gap?: { from: string; to: string } };
  };
  completed_through?: string;
  cancel_requested: boolean;
  resumed_by?: number;
  /** A daily task retried automatically: how many retries came before it (absent: none). */
  attempt?: number;
  /** When a failed daily task is retried automatically (UTC); absent when it is not. */
  retry_at?: string;
  queued_at: string;
  finished_at?: string;
};
export type Daily = {
  enabled: boolean;
  start?: string;
  last_run?: { day: string; at: string; outcome: string; task?: number; retry_at?: number; boj?: { outcome: string; task?: number } };
  /** The daily compute (docs/spec/data.md §1.1): the last day it brought the derived store and the operations to. */
  compute?: { day: string; at: string; outcome: "DONE" | "DERIVED_FAILED"; attempts: number; retry_at?: number };
};
export type Settings = { target_gross_budget_jpy: number; minimum_purchasable_lots: number };
/** A run's budget when it follows the Strategy's own cash (`u64::MAX` of the Service: no price cap). */
export const isBudgetUncapped = (budget: number) => budget >= 1e18;
/** The saved Settings: the conditions above, and whether the trial calculations withhold the tax (docs/spec/costs.md). */
export type SavedSettings = Settings & { withholding_tax: boolean; budget_follows_cash?: boolean };
/** The Settings as a run's fields start from them. */
export type RunBasis = Settings & { withholding_tax?: boolean; budget_follows_cash?: boolean };
export type Snapshot = {
  /** Whether the screens read the synthetic demo instead of the fetched data (runtime.md §1.6). */
  demo: boolean;
  /** The synthetic data made for pictures (runtime.md §1.6.1); absent from a Service that predates it. */
  showcase?: boolean;
  /** The Service is the public demo (runtime.md 1.6.3, `public-demo`): it answers only the calls of its table, so the screens offer only those. Absent from a Service that predates it. */
  public_demo?: boolean;
  /** The made-up pair beside the real ones (runtime.md 1.6.2); absent from a Service that predates it. */
  /** The made-up pair; `account` is its made-up account (runtime.md 1.6.2 にせの約定: id "x1", provider synth-fx, PAPER, stage 2), null while off. */
  fx_synthetic?: { on: boolean; pair: string; shown_as: string; account?: { account_id: string; name: string; provider: string; env?: string; stage: number } | null };
  jquants: {
    credential: Credential;
    rate_limit_per_minute: number | null;
    rate_limit_error: string | null;
    connection: JquantsConnection | null;
    daily: Daily;
    daily_hour_jst: number;
    daily_compute_hour_jst: number;
    coverage: { first: string; last: string; instruments: number; fetched_at: string | null } | null;
  };
  boj: {
    connection: BojConnection | null;
    coverage: { first: string; last: string; fetched_at: string | null } | null;
  };
  settings: SavedSettings | null;
  tasks: Task[];
  /** The sources the app reads from by itself (data.md 2.3): what each is and what the data root holds of it. Absent from a Service before them. */
  sources?: BuiltinSourceState[];
  /** The kinds of real data held (the demo's synthetic bars are not counted). Absent from a Service before them. */
  data_kinds?: { jp_equity: boolean; fx: boolean };
  /** The Data Plane is of the previous format: nothing reads it until it is moved (`upgrade`) or fetched again; `coverage` is null meanwhile. */
  data_plane_format_outdated?: boolean;
  /** The data is encrypted and its key is not on this machine (a data root copied from another machine or user): it is fetched again. */
  data_key_missing?: boolean;
};
/** A built-in source of `GET /api/setup` (data.md 2.3): data only, no account; fetched by the Service or imported by hand. */
export type BuiltinSourceState = {
  id: string; name: string; kind: "DATA"; markets: string[]; needs_key: boolean; arrival: "FETCHED" | "IMPORTED"; holds: boolean;
  relations: { relation: string; rows: number; first: string | null; last: string | null }[];
  series: { file: string; kept: boolean }[];
};
export type Plan = {
  plan_id: string;
  source: Source;
  from: string;
  to: string;
  target: "ALL_INSTRUMENTS" | "USDJPY";
  daily: boolean;
  /** J-Quants only: the upper bound of requests and minutes at the saved limit. */
  estimate: { requests: number; per_minute: number; minutes: number } | null;
};

export class ApiError extends Error {
  constructor(public status: number, message: string, public code?: string, public details?: unknown, public flags?: { retryable?: boolean; needs_human?: boolean }) {
    super(message);
  }
}

/** Shown when the Service does not answer (stopped, restarting) or the connection broke. */
/** A line of an fx_trial_vary run with `"stream": true` (qql.md 2.11c). */
export type VaryLine =
  | { type: "start"; total_runs: number; columns: string[]; max_runs?: number; /** The run's number, to stop it by (qql.md 2.11c). */ job?: string | number }
  | { type: "stage"; stage: number; runs: number; around: number[][] }
  | { type: "rows"; done: number; rows: unknown[][] }
  /** Several pairs: the runs tried on any pair so far, while their rows wait for the last pair (qql.md 2.11b). */
  | { type: "tried"; tried: number; pairs: number }
  | { type: "done"; result: Record<string, unknown> & { run_id: string; run_page: string } }
  /** Asked to finish early: no more stages after these (qql.md 2.11c), just before `done`. */
  | { type: "finished"; stages: number }
  | { type: "error"; error: { code: string; message: string } };

/** One side of E over the instruments (qql.md 2.8 「e の両側の数字」): above 1 by E − 1, or below 1 by 1 − E. */
export type ESide = { instruments: number; sum: number | null; top_1_sum: number | null; top_5_sum: number | null; top_10_sum: number | null; effective: number | null };
/** Per size `times`, the instruments at `times` or more beside those at 1/`times` or less. */
export type ETail = { times: number; gains: { instruments: number; sum: number | null }; losses: { instruments: number; sum: number | null }; net_instruments: number; net: number | null };
/** The two sides of E, sizes and all (absent from an older Service). */
export type ESides = { gains?: ESide; losses?: ESide; net?: number | null; gain_to_loss?: number | null; tails?: ETail[] };
/** How a point of a `sample` spread its trades over the instruments (qql.md 2.8 「sample の点の instruments」). */
export type PointInstruments = ESides & { traded?: number; trades_per_instrument?: { mean?: number } | null; e?: { median?: number; mean?: number } | null; above_1?: number | null };
/** A line of an `instruments` run with `"stream": true` (qql.md 2.8 途中経過). */
export type InstrumentsLine =
  | { type: "start"; job?: string | number; total_runs: number; max_runs: number }
  | { type: "stage"; stage: number; points: number; planned_runs: number; instruments: number; sessions: number; evaluations: number }
  /** A point done (in the order they end, not by name): as the answer's point, with `stage`, without `series`. */
  | { type: "point"; done: number; planned_runs: number; running_ms: number; remaining_ms: number; point: Record<string, unknown> }
  | { type: "done"; result: Record<string, unknown> & { run_id: string; run_page: string; elapsed_ms?: number; query?: unknown } }
  | { type: "error"; error: { code: string; message: string } };

export const UNREACHABLE = "Serviceに接続できません。QuantsDig を起動して（アプリを開くか、`quantsdig start`）から、もう一度操作してください（入力は残っています）。";

/** Runs a network step; a failure other than the caller's abort becomes {@link UNREACHABLE}. */
async function reach<T>(step: () => Promise<T>): Promise<T> {
  try {
    return await step();
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError") throw error;
    throw new ApiError(0, UNREACHABLE, "SERVICE_UNREACHABLE");
  }
}

/** Runs a query with `"stream": true`: each NDJSON line to `onLine`, a line `error` thrown, the `done` line's result returned. */
async function runStream<L extends { type: string }>(query: unknown, onLine: (line: L) => void, signal?: AbortSignal): Promise<Record<string, unknown> & { run_id: string; run_page: string }> {
  const response = await reach(() => fetch("/api/qql/run", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ query, stream: true }), signal }));
  if (!response.ok || !response.body) {
    const value = await response.json().catch(() => null) as { error?: { code?: string; message?: string } } | null;
    const code = value?.error?.code, message = value?.error?.message ?? UNREACHABLE;
    throw new ApiError(response.status, code ? `${message}（${code}）` : message, code);
  }
  const reader = response.body.getReader(), decoder = new TextDecoder();
  let held = "", done: (Record<string, unknown> & { run_id: string; run_page: string }) | undefined;
  const take = (text: string) => {
    if (!text.trim()) return;
    const line = JSON.parse(text) as L & { error?: { code: string; message: string }; result?: Record<string, unknown> & { run_id: string; run_page: string } };
    if (line.type === "error" && line.error) throw new ApiError(500, `${line.error.message}（${line.error.code}）`, line.error.code);
    if (line.type === "done") done = line.result;
    onLine(line);
  };
  for (;;) {
    const { value, done: end } = await reach(() => reader.read());
    if (value) held += decoder.decode(value, { stream: true });
    const lines = held.split("\n");
    held = lines.pop() ?? "";
    lines.forEach(take);
    if (end) break;
  }
  take(held + decoder.decode());
  if (!done) throw new ApiError(0, UNREACHABLE, "SERVICE_UNREACHABLE");
  return done;
}

export async function request<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const response = await reach(() => fetch(path, body === undefined
    ? { method, signal }
    : { method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body), signal }));
  const value = await response.json().catch(() => null) as { error?: { code?: string; message?: string; details?: unknown; retryable?: boolean; needs_human?: boolean } } | null;
  if (!response.ok) {
    const code = value?.error?.code;
    const message = value?.error?.message ?? UNREACHABLE;
    throw new ApiError(response.status, code ? `${message}（${code}）` : message, code, value?.error?.details, { retryable: value?.error?.retryable, needs_human: value?.error?.needs_human });
  }
  return value as T;
}

/** What the check for a new version read (docs/spec/runtime.md 1.9); the API answers the screen of this machine only. */
export interface Updates {
  check: boolean; place: string; sends: string; current: string | null;
  latest: { version: string; pub_date?: string; notes?: string; download_page?: string } | null;
  newer: boolean | null; checked_at: string | null; error: string | null;
  announcements: { id: string; date: string; text: string; level: "info" | "important" | string; read: boolean }[];
}

/** The terms and the data handling the Service carries, and whether this machine agreed to their versions (docs/spec/runtime.md 1.10). */
export type LegalDocument = { id: "terms" | "privacy" | string; title: string; version: string; text: string; agreed: { version: string; at: string } | null };
export type Consent = { needed: boolean; documents: LegalDocument[] };

export const consentApi = {
  get: () => request<Consent>("GET", "/api/consent"),
  /** Agrees to the versions read on the screen; a version that changed meanwhile is refused (409 CONSENT_VERSION). Taken at this machine's own screen only. */
  agree: (documents: LegalDocument[]) => request<Consent>("POST", "/api/consent", { agree: documents.map(d => ({ document: d.id, version: d.version })) }),
};

/** A trading unit of an instrument (data.md §4.25): `shares` null is back to the usual 100 shares from `from`. */
export type LotSizeRow = { code: string; from: string; shares: number | null };
/** `bundled`: the rows of the table the build carries, read where `rows` say nothing of a code. */
export type LotSizes = { relation: string; usual: number; rows: LotSizeRow[]; bundled?: LotSizeRow[] };
/** The unit a run counted for an instrument a Strategy names: `person` (a row in the table, also one back to the usual), `bundled` (no row of a person's; the table the build carries says it) or `usual` (neither, 100 shares). */
export type NamedUnit = { code: string; shares: number; source: "person" | "bundled" | "usual" };

export const lotSizeApi = {
  list: () => request<LotSizes>("GET", "/api/lot-sizes"),
  /** Adds rows (never rewrites them); without `from` a row holds from the first day. Taken at this machine's own screen only, not on synthetic data. */
  save: (rows: { code: string; shares: number | null; from?: string }[]) =>
    request<{ added: number; same: number; rows: LotSizeRow[] }>("POST", "/api/lot-sizes", { rows }),
};

/** The folders of earlier names the desktop app could not choose a home between (names only: the app started with a new place). Empty when it chose, or is not the desktop app. */
export const earlierHomesApi = {
  get: () => request<{ undecided: string[] }>("GET", "/api/earlier-homes"),
};

export const updatesApi = {
  get: () => request<Updates>("GET", "/api/updates"),
  settings: (check: boolean) => request<Updates>("PUT", "/api/updates/settings", { check }),
  check: () => request<Updates>("POST", "/api/updates/check", {}),
  read: (id: string) => request<Updates>("POST", `/api/updates/announcements/${encodeURIComponent(id)}/read`, {}),
};

/** The made-up pair (runtime.md 1.6.2): on or off, from any device that reaches the Service but the LAN (403 LAN_LOCAL_ONLY), 409 DEMO_ACTIVE on the demo. */
export const fxSyntheticApi = {
  set: (on: boolean) => request<{ fx_synthetic: { on: boolean } }>("POST", "/api/fx/synthetic", { on, human_confirmed: true }),
};

/** The made-up pair's account (its orders fill at the made-up venue), read from the setup; none while off or before the Service has it. */
export async function madeUpAccount(): Promise<{ id: string; name: string } | null> {
  const a = (await setupApi.snapshot()).fx_synthetic?.account;
  return a && a.stage >= 2 ? { id: a.account_id, name: a.name } : null;
}

export const setupApi = {
  snapshot: () => request<Snapshot>("GET", "/api/setup"),
  saveCredential: (apiKey: string) =>
    request<{ credential: Credential }>("PUT", "/api/setup/credentials/jquants", { api_key: apiKey }),
  saveRateLimit: (perMinute: number) =>
    request<{ rate_limit_per_minute: number }>("PUT", "/api/setup/jquants/rate-limit", { per_minute: perMinute }),
  checkJquants: () => request<JquantsConnection>("POST", "/api/setup/jquants/check", {}),
  checkBoj: () => request<BojConnection>("POST", "/api/setup/boj/check", {}),
  plan: (plan: { source: Source; from: string; to: string; daily: boolean }) =>
    request<Plan>("POST", "/api/setup/plans", plan),
  confirm: (planId: string) =>
    // `set_aside`: the folder the data this machine could not open was moved to before the fetch (nothing is deleted), or null.
    request<{ task: Task; set_aside?: string | null }>("POST", `/api/setup/plans/${encodeURIComponent(planId)}/confirm`, { human_confirmed: true }),
  cancel: (id: number) => request<{ task: Task }>("POST", `/api/setup/tasks/${id}/cancel`, {}),
  resume: (id: number) => request<{ task: Task }>("POST", `/api/setup/tasks/${id}/resume`, {}),
  disableDaily: () => request<{ daily: Daily }>("PUT", "/api/setup/jquants/daily", { enabled: false }),
  /** Moves a Data Plane of the previous format to the current one without fetching (`quantsdig upgrade-data-plane`); an older format is refused (409). */
  upgrade: () => request<{ upgraded: boolean; view?: number }>("POST", "/api/setup/upgrade", { human_confirmed: true }),
  finishDemo: () => request<{ demo: boolean }>("POST", "/api/setup/demo/finish", { human_confirmed: true }),
  saveSettings: (settings: SavedSettings) => request<{ settings: SavedSettings }>("PUT", "/api/setup/settings", settings),
};

// The 分析指標 API (docs/spec/runtime.md §1.2, feature.md).

export type Span = { start: number; end: number };
export type DslDiagnostic = { code: string; message: string; span: Span };
export type Scope = "Instrument" | "Market" | "Group";
export type FeatureOutput = {
  scope: Scope;
  group_alias: string | null;
  kind: "number" | "condition";
  unit: string | null;
  type_label: string;
  aggregate: boolean;
};
export type ParamKind = "Int" | "Number" | "Bool";
export type ParamValue = number | boolean;
export type Parameter = {
  name: string; kind: ParamKind; default: ParamValue;
  /** The `@comment` line written just above the `$parameter` (absent when none). */
  comment?: string;
  /** The `@range from..to` written just above a number's `$parameter`: the range a search varies it over (absent when none; strategy.md). */
  range?: { from: number; to: number };
};
export type OutlineNode = {
  kind: "call" | "binary" | "unary" | "field" | "param" | "literal" | "timestamp";
  label: string;
  span: Span;
  type_label: string;
  children: [string, OutlineNode][];
};
export type Analysis = {
  diagnostics: DslDiagnostic[];
  save_diagnostics: DslDiagnostic[];
  output: FeatureOutput | null;
  parameters: Parameter[];
  inputs: { alias: string; interface_id: string; primary: boolean }[];
  fields: string[];
  draft: { name: string; description: string } | null;
  outline: OutlineNode | null;
  warmup_observations: number | null;
  reads_from_start: boolean;
  digest: string | null;
  /** The calls of saved Features in the source, with the expression each stands for. */
  calls: FeatureCall[];
};
export type FeatureCall = { name: string; feature_id: string; version: number; span: Span; expanded: string };
export type FunctionHelp = { name: string; params: { name: string; default: number | null }[]; summary: string; example: string };
export type InterfaceHelp = { interface_id: string; asset_id: string; label: string; fields: { name: string; label: string; unit: string }[] };
/** A saved Feature a formula can call by its name (its latest shown version). */
export type CallableFeature = {
  name: string;
  feature_id: string;
  version: number;
  description: string;
  inputs: { alias: string; interface_id: string; primary: boolean }[];
  parameters: Parameter[];
  output: FeatureOutput | null;
};
/** `position` lists the fixed fields of the held position (Exit and exit1); both it and `interfaces` come from the checker's own tables. */
/** A reserved word and where it may be written (`feature_declaration`, `strategy_declaration`, `declaration_modifier`, `import_alias`, `track_line`, `start`, `expression`). */
export type KeywordHelp = { name: string; place: string; detail: string };
/** A statement of a Strategy script (`entry`, `exit`, `exit1`, `select`) and the named arguments it takes besides its conditions (`score`, `threshold`, `signal`, `ratio`). From the parser's own table. */
export type ScriptStatementHelp = { name: string; detail: string; args: { name: string; detail: string }[] };
export type Help = { interfaces: InterfaceHelp[]; keywords: KeywordHelp[]; position: { name: string; label: string; unit: string }[]; functions: FunctionHelp[]; features: CallableFeature[]; script?: { statements: ScriptStatementHelp[] } };
/** A span of a Strategy script, in characters (Unicode scalars) from its start; `end` is exclusive. */
export type ScriptSpan = { start: number; end: number };
/** `name = expression` of a Japanese-stock script, as `analyze` reports it: the whole statement (`span`), the expression (`body`), what it reads, and whether a later statement uses it. */
export type JpScriptVariable = { name: string; span: ScriptSpan; body: ScriptSpan; kind: "market" | "position"; used: boolean; comment: string | null; /** The `@label` and `@color` written on it (for a `chart(…)` line). */ label?: string | null; color?: string | null };
/** The same of an FX script: `analyze` names the variable and its comment only (no place, no kind; a `chart(…)` is not written in an FX script). Read where a variable is written from the text, never from the analysis. */
export type FxScriptVariable = { name: string; comment: string | null };
/** A variable as the analysis of either market reports it: tell them apart with `isJpVariable` before reading what only a Japanese-stock script has. */
export type ScriptVariable = JpScriptVariable | FxScriptVariable;
export const isJpVariable = (v: ScriptVariable): v is JpScriptVariable => "span" in v && v.span != null;
/** One condition of `entry(…)`, `exit(…)`, `exit_held(…)`, `exit1(…)`〜`exit4(…)` or `select(…)`; `name` is the variable when the condition is a bare variable, `expanded` the expression with the variables written out. */
export type ScriptArgument = { call: "entry" | "exit" | "exit_held" | "exit1" | "exit2" | "exit3" | "exit4" | "select"; index: number; name?: string | null; span: ScriptSpan; expanded: string };
/** A comment of the script (`text` after the `#`), apart from its meaning. */
export type ScriptAnnotation = { text: string; span: ScriptSpan; trailing: boolean };
export type FeatureVersion = {
  feature_id: string;
  version: number;
  name: string;
  description: string;
  purpose: string;
  source: string;
  digest: string;
  saved_at: string;
  hidden: boolean;
};
export type Feature = { feature_id: string; versions: FeatureVersion[] };
export type PreviewContext = {
  sessions: string[];
  first: string | null;
  last: string | null;
  /**
   * `stock`: an ordinary domestic stock the universe can hold on some day (false for ETFs, REITs and the like).
   * `listed_at_last`: still in the source on the last priced day (false once it has left the market).
   */
  instruments: { instrument_id: string; code: string | null; name: string | null; stock?: boolean; listed_at_last?: boolean }[];
  groups: { key: string; name: string | null }[];
  default_instrument: string | null;
};
export type Target = { kind: "instrument" | "group"; id: string } | { kind: "market" };
/** The source of a Preview: the entered source, or a saved version. */
export type PreviewSource = { source: string } | { feature_id: string; version: number };
export type PreviewRequest = PreviewSource & {
  parameters: Record<string, ParamValue>;
  from: string;
  to: string;
  target: Target;
};
export type Point = {
  day: string;
  available_time: string;
  value: number | null;
  reason: string | null;
  admitted: number | null;
  excluded: number | null;
};
export type PreviewResult = {
  output: FeatureOutput;
  points: Point[];
  source_close: (number | null)[] | null;
  range_hint: { first_output_day: string | null; warmup_observations: number };
  saved: { feature_id: string; version: number; digest: string } | null;
};
export type Evidence = {
  day: string;
  members: { instrument_id: string; group_key: string | null }[];
  admitted: number | null;
  excluded: number | null;
  value: number | null;
  reason: string | null;
};
export type SaveRequest = {
  feature_id?: string;
  name: string;
  description: string;
  purpose: string;
  source: string;
  human_confirmed: true;
};

export const featureApi = {
  list: () => request<{ features: Feature[] }>("GET", "/api/features"),
  /**
   * The help the editors complete from. `lang` "en" asks for the descriptions in English (`?lang=en`); a Service that does not know the question (it answers an error) is
   * asked again without it, and one that ignores it answers in Japanese: the screen then shows Japanese, as it always did.
   */
  help: (lang: "ja" | "en" = "ja") =>
    lang === "en" ? request<Help>("GET", "/api/features/help?lang=en").catch(() => request<Help>("GET", "/api/features/help")) : request<Help>("GET", "/api/features/help"),
  analyze: (source: string, signal?: AbortSignal) => request<Analysis>("POST", "/api/features/analyze", { source }, signal),
  context: () => request<{ context: PreviewContext; settings: RunBasis | null; demo: boolean }>("GET", "/api/features/context"),
  preview: (body: PreviewRequest, signal?: AbortSignal) => request<PreviewResult>("POST", "/api/features/preview", body, signal),
  evidence: (body: PreviewRequest & { day: string }, signal?: AbortSignal) =>
    request<Evidence>("POST", "/api/features/preview/evidence", body, signal),
  save: (body: SaveRequest) => request<{ feature_id: string; version: number }>("POST", "/api/features", body),
  hide: (featureId: string, version: number) =>
    request<{ hidden: true }>("POST", `/api/features/${encodeURIComponent(featureId)}/versions/${version}/hide`, {}),
};

// Parts (docs/spec/strategy.md 2.2a): fragments of a script that a script `use`s.
export type PartExport = { name: string; reads_position: boolean; parameters: string[] };
export type PartVersion = {
  part_id: string; version: number; name: string; description: string; source: string; saved_at: string; hidden: boolean;
  exports: PartExport[];
};
export type Part = { part_id: string; versions: PartVersion[] };
/** `parameters` and `inputs` are the source's own lines (`$N: 20`, `input primary s: equity_bar`). */
export type PartAnalysis = { diagnostics: DslDiagnostic[]; parameters: string[]; inputs: string[]; exports: PartExport[] };
export const partApi = {
  list: () => request<{ parts: Part[] }>("GET", "/api/parts"),
  analyze: (source: string, signal?: AbortSignal) => request<PartAnalysis>("POST", "/api/parts/analyze", { source }, signal),
  save: (body: { part_id?: string; name: string; description: string; source: string }) =>
    request<{ part_id: string; version: number }>("POST", "/api/parts", { ...body, human_confirmed: true }),
  hide: (partId: string, version: number) =>
    request<{ hidden: true }>("POST", `/api/parts/${encodeURIComponent(partId)}/versions/${version}/hide`, {}),
};

/** A UTC timestamp of the Service in JST. */
/** The JST time of day of seconds since the epoch, as `HH:MM`. */
export function jstClock(epochSeconds: number): string {
  return new Date(epochSeconds * 1000).toLocaleTimeString("ja-JP", { timeZone: "Asia/Tokyo", hour: "2-digit", minute: "2-digit" });
}

export function jst(timestamp: string): string {
  return new Date(timestamp).toLocaleString(localeOf(), { timeZone: "Asia/Tokyo", ...(localeOf() === "ja-JP" ? {} : { timeZoneName: "short" }) });
}

// The Strategy API (docs/spec/runtime.md §1.2, strategy.md §6).

/** A number in 0..1 or a reference `$name` to a Number parameter. */
export type Threshold = number | string;
/** The Strategy as written (docs/spec/strategy.md §2.2): one `script`, and the numbers it does not carry. */
export type StrategyDefinition = {
  script: string;
};
export type StrategyVersion = StrategyDefinition & {
  strategy_id: string;
  version: number;
  /** The first line of the description. */
  name: string;
  description: string;
  saved_at: string;
  /** Left out of the change history by an overwrite (still readable by id and version). */
  hidden?: boolean;
  /** The holding limit this version carried before the limit became a run condition (read-only). Absent for a version that had none to record: a version saved after the move, or one that had no limit. */
  former_max_positions?: number;
  /** The market the script trades: "fx" for one that starts with `market(fx, …)` (strategy.md 2.2b), else "jp"; absent from a Service before FX Strategies. */
  market?: "fx" | "jp";
  /** An FX script's market as the Service read it: the asset it trades (null: no pair, any pair it is bound to or tried on) and its frame. */
  fx?: { asset: string | null; frame: string };
};
/** The rules of an FX script as fx_trial reads them (the `let`, `long` and `short` of the query). */
export type FxRules = {
  /** null: the script names no pair (the trial says which). */ asset: string | null; frame: string; let: Record<string, string>; long: unknown; short: unknown;
  /** The script's `hours(…)` (strategy.md 2.2a): the trial runs in them, and a query may not write other hours. */
  hours?: { entry_jst?: [string, string][]; flat_jst?: string } | null;
};
export type StrategyRole = "filter" | "entry" | "selection" | "exit" | "exit_held" | "exit1" | "exit_signal";
export type StrategyDiagnostic = DslDiagnostic & { role: StrategyRole | "threshold" | "allocation" | "exit1_ratio" | null };
export type StrategyAnalysis = {
  diagnostics: StrategyDiagnostic[];
  parameters: Parameter[];
  imports: { alias: string; asset_id: string; interface_id: string; primary: boolean; /** The market divisions of a primary import written with `markets` (null for none: all markets). */ markets?: number[] | null; /** The price band of a primary import written with `price` (yen, either side null when open; null for none). */ price_band?: { min: number | null; max: number | null } | null }[];
  outlines: Partial<Record<StrategyRole, OutlineNode>>;
  /** The `name = …` statements, the conditions of the calls and the comments of the script. */
  variables: ScriptVariable[];
  arguments: ScriptArgument[];
  annotations: ScriptAnnotation[];
  /** The `chart(…)` statements of the script. */
  charts: ChartStatement[];
  /** The calls of saved Features, by the role they are written in. */
  calls: (FeatureCall & { role: StrategyRole })[];
  /** The `use` lines (parts): the version written and the one that resolves now (docs/spec/strategy.md 2.2a). Absent from a Service without parts. */
  parts?: PartUse[];
  draft: { name: string; description: string } | null;
  entry_threshold: number | null;
  /** "fx" for an FX script (its Japanese-stock items are then empty), absent or "jp" otherwise. */
  market?: "fx" | "jp";
  /** An FX script's rules, null while it has an error. */
  fx?: FxRules | null;
};
/** One `use 部品[@版](…) as 別名` line of a script. `version`: the version the line names (null: the latest that is not hidden); `resolved_version`: the one it reads now (null: not saved). */
export type PartUse = { name: string; prefix: string; version: number | null; resolved_version: number | null; span: Span };
export type StrategySaveRequest = StrategyDefinition & {
  strategy_id?: string;
  name: string;
  description: string;
  /** With `strategy_id` and `replaces`: that version is left out of the change history. */
  overwrite?: boolean;
  /** The version the edit started from; the server refuses (409 `STRATEGY_CHANGED`) when it is no longer the latest. */
  replaces?: number;
  human_confirmed: true;
};
export type StrategySource = { definition: StrategyDefinition } | { strategy_id: string; version: number };
/** The broker's commission table (docs/spec/costs.md §3); absent = `RATE`, the commission rate. */
export type Provider = "RATE" | "TACHIBANA" | "IB_FIXED" | "MOOMOO" | "KABU_SOR" | "KABU_NO_SOR";
export const PROVIDERS: { id: Provider; label: string }[] = [
  { id: "RATE", label: "手数料率を指定（比較用）" },
  { id: "TACHIBANA", label: "立花証券 e支店（個別手数料コース）" },
  { id: "IB_FIXED", label: "Interactive Brokers（固定 0.088%・最低88円）" },
  { id: "MOOMOO", label: "0円（売買手数料なし）" },
  { id: "KABU_SOR", label: "kabuステーション（SOR注文・0円）" },
  { id: "KABU_NO_SOR", label: "kabuステーション（SORなし・約定代金ごとの表）" },
];
export type StrategyConditions = {
  from: string;
  to: string;
  /** Yen as a decimal string. */
  initial_cash: string;
  /** Only `RATE` uses `commission_rate`; the others charge their own table. */
  provider?: Provider;
  commission_rate: number;
  slippage_bps: number;
  /** The run's own conditions of which instruments are candidates: always named, the Settings' values only start the fields (docs/spec/strategy.md §2.1). */
  minimum_purchasable_lots: number;
  target_gross_budget_jpy: number;
  budget_follows_cash: boolean;
  /** At most this many instruments held, the cash split evenly over the day's buys; `null` for no limit. The run's, always named (docs/spec/strategy.md §2.1). */
  max_positions: number | null;
  /** The most one instrument may cost, in yen; absent when not specified (a Preview or `vary` run only: operations, practices and Paper do not keep it, docs/spec/quantity-engine.md §4.8b). */
  position_budget?: number;
  /** The run's account when not the cash one (quantity-engine.md 4.1c): margin, its terms taken from the provider's declaration. Absent: cash. */
  account_spec?: AccountSpecRequest;
  parameters: Record<string, ParamValue>;
};
/** What a trial asks of its account (4.1c): margin used, the interest where the provider declares none, the leveraged products' rate, a leverage limit. */
export type AccountSpecRequest = { margin: true; interest_rate?: number; leveraged_products?: true; max_leverage?: number };
export type EquityPoint = {
  as_of: string; cash: number; equity: number;
  /** The cash plus the acquisition cost of what is held (a moving average, commissions in the cost): the assets without the unrealized gain. Computed by the engine from its ledger, so a split or consolidation is right. Absent from a result of an older engine. */
  book?: number;
};
/** `cost` is the commission plus the tax withheld; `tax` is the tax part (absent when none was withheld). */
export type FillRow = { order_id: number; instrument_id: string; fill_time: string; quantity: number; price: number; cost: number; tax?: number;
  /** A margin run's sell: the interest paid on what it repays (not in `cost`; quantity-engine.md 4.1b). Absent otherwise. */
  interest?: number };
export type DayEvent = {
  event: "day";
  day_index: number;
  total_days: number;
  observation_time: string;
  decision_time: string;
  equity: EquityPoint | null;
  fills: FillRow[];
};
export type OrderCounts = { FILLED: number; REJECTED: number; UNFILLED: number; CANCELLED: number };
export type PreviewFailure = {
  code: string;
  message: string;
  diagnostics: StrategyDiagnostic[];
};
/** `recovery` is null when the equity had not recovered by the last valuation; `days` are calendar days to the recovery or the last valuation. */
export type DrawdownPeriod = { peak: string; trough: string; recovery: string | null; depth: number; days: number };
export type YearRow = {
  year: number;
  first: string;
  last: string;
  start_equity: number;
  end_equity: number;
  total_return: number;
  maximum_drawdown: number;
  fills: number;
};
/** The decisions table counted by the Preview: rows by outcome, NOT_QUALIFIED rows by reason (only codes that occurred), and what became of the BUY and SELL signals. */
export type DecisionCounts = {
  total: number;
  outcomes: Record<string, number>;
  not_qualified: Record<string, number>;
  buys: { signals: number; filled: number; insufficient_cash_at_open: number; no_open_price: number; limit_day_unfilled: number; insufficient_volume: number; cancelled: number; pending: number };
  /** Informational (not end-states of a signal): orders the volume cap shortened, and days a SELL or an ADD stayed pending at a price limit. */
  volume_capped?: number;
  limit_day_waits?: number;
  sells: { signals: number; filled: number; cancelled: number; pending: number };
};

/** A holding carried over days without a price row (strategy.md §3.2). The fields after `days` are absent in a result written before 2026-11-03. */
export type UnquotedHolding = {
  instrument_id: string; first_observation: string; last_observation: string; days: number;
  quantity?: number;
  /** The shares at the last price: a reference, not what a sale brings. */
  market_value?: number; equity_share?: number; last_price?: number;
  /** DELISTED: the last price-less day is on or after the delisting day. SOURCE_NULL_PRICE: the source has the row with no price (a halt or no trade). PRICE_MISSING: no row. */
  cause?: "DELISTED" | "SOURCE_NULL_PRICE" | "PRICE_MISSING" | "";
  /** From the delisting notices; announced_on null with a delisting_date is a decision day unknown. */
  delisting_date?: string | null; announced_on?: string | null;
  /** Still held at the end with the row still missing on the last day: neither sold nor settled. */
  unresolved?: boolean;
  /** For an unresolved holding: the cash the purchase took (average fill price × shares; no commission), still tied up. */
  committed_cost?: number;
  /** The SELL waits for a price row (no fill is made up). */
  sell_pending?: boolean;
  /** "UNKNOWN" for an unresolved delisted holding: the cash and its date are not in the data (not cashed, not zero). */
  settlement?: string;
};

/** One row of the totals of the holdings whose price rows ran out (strategy.md §3.2): numbers only. `cause` null is the whole. */
export type UnquotedTotalsRow = {
  cause: "DELISTED" | "SOURCE_NULL_PRICE" | "PRICE_MISSING" | null;
  /** Holdings that had price-less days (the ones whose price came back too) and the days added up. */
  instruments: number; days: number;
  /** DELISTED only: the holdings whose decision day (`announced_on`) is unknown. */
  delisting_decision_unknown: number;
  /** Still held at the end with no price (neither sold nor settled): how many, the shares, the shares at the last close, the cash the purchases took, and the share of the final equity the value is. */
  unresolved_instruments: number; unresolved_quantity: number; unresolved_market_value: number; unresolved_committed_cost: number;
  unresolved_share_of_final_equity: number;
};
export type UnquotedValuation = { final_equity: number; total_return: number };
/** The totals the result gives beside the holdings (absent in a result written before they were added). Their shares are of `final_equity`; a holding's own `equity_share` is of the equity on its last price-less day. */
export type UnquotedTotals = {
  as_of: string;
  final_equity: number; initial_cash: number;
  by_cause: UnquotedTotalsRow[];
  all: UnquotedTotalsRow;
  /** Null when no holding is unresolved. The valuation with the unresolved holdings at zero (the tax is not recalculated: `tax_change` 0). */
  unresolved_range: null | { reduced_by: number; at_last_price: UnquotedValuation; at_zero: UnquotedValuation; tax_change: number };
};

/** The closed trades of a run added up (docs/spec/strategy.md §3.2 `trades`); yen after costs and tax. Absent in a result written before it was added. */
export type TradeTotals = {
  closed: number; open: number; wins: number; losses: number;
  pnl_sum: number; win_pnl_sum: number; loss_pnl_sum: number; holding_days_sum: number;
  average_pnl: number | null; average_win: number | null; average_loss: number | null; payoff_ratio: number | null; average_days: number | null;
};

export type StrategyResult = {
  event: "complete";
  preview_id: string;
  total_days: number;
  decision_start: string;
  decision_end: string;
  result: {
    initial_cash: number;
    final_cash: number;
    initial_equity: number;
    final_equity: number;
    /** The tax withheld over the period (negative: refunded); `final_equity + taxes_paid` is before tax. */
    taxes_paid?: number;
    total_return: number;
    maximum_drawdown: number;
    /** `as_of` of the maximum drawdown's peak and bottom; null without a drawdown. */
    maximum_drawdown_peak: string | null;
    maximum_drawdown_trough: string | null;
    /** The deepest drawdown periods, deepest first (quantity-engine.md §5). */
    drawdowns: DrawdownPeriod[];
    /** One row per calendar year of the valuations. */
    years: YearRow[];
    equity_curve: EquityPoint[];
  };
  counts: { fills: number; orders: OrderCounts };
  decisions: DecisionCounts;
  trade_dates: { date: string; time: string; buys: number; sells: number }[];
  unquoted_holdings: UnquotedHolding[];
  /** The totals, the range of the valuation and the shares of the final equity of the holdings whose price rows ran out. */
  unquoted_totals?: UnquotedTotals | null;
  /** Role values the decisions could not use, one per instrument, day and role (day order, then instrument, then filter, entry, exit, exit1): a held instrument's unknown Exit or exit1 (kept without it), or a value that could not be computed (the instrument skipped on the day). */
  unknown_cells: { instrument_id: string; decision_time: string; role: StrategyRole; reason: string }[];
  /** Splits or consolidations that left a held position a fraction of a share: rounded down, the fraction (new shares) paid in cash at the last close restated per new share (quantity-engine.md §4.5). Absent before 2026-10-24. */
  fractional_adjustments?: { instrument_id: string; effective_time: string; factor: number; quantity_before: number; quantity_after: number; fraction: number; cash_in_lieu: number }[];
  open_positions: number;
  trades?: TradeTotals | null;
  /** What the run was asked (the candidate conditions are echoed only by a Service that reads them as the run's). */
  request: Omit<StrategyConditions, "minimum_purchasable_lots" | "target_gross_budget_jpy" | "budget_follows_cash" | "max_positions"> & Partial<Pick<StrategyConditions, "minimum_purchasable_lots" | "target_gross_budget_jpy" | "budget_follows_cash" | "max_positions">> & { settings: Settings;
    /** The unit counted for each instrument the Strategy names (data.md §4.25); absent when it names none, and from a Service before it. */
    named_units?: NamedUnit[] };
};
export type RoleValue = { value: number | null; reason: string | null };
export type DecisionRow = {
  observation_day: string;
  decision_time: string;
  instrument_id: string;
  qualification: string;
  order_qualification: string;
  filter: RoleValue | null;
  entry: RoleValue;
  /** Present when the Strategy has a Selection; read for a row the Entry allowed. */
  selection?: RoleValue;
  /** An Exit that reads the held position has no value and no reason on rows of instruments not held. */
  exit: RoleValue;
  /** Present when the Strategy has an exit1; computed for a held position with a stage still to sell (the condition of the next stage: exit2〜exit4 come in the same value, guarded by `position.stage`). */
  exit1?: RoleValue;
  held: boolean;
  /** What the decision read of the held position, when it read it. */
  position?: PositionView;
  outcome: string;
  adopted: boolean;
};
export type PositionView = {
  bars_held: number;
  entry_price: number;
  first_entry_price: number;
  high_since_entry: number | null;
  lots: number;
  stage: number;
  /** The Exit's top-level `|` operands and their values. */
  exit_terms: ({
    text: string;
    /** The variable a term is and its `@comment`, when the result's script is known (a `definition` or `strategy_id`+`version` in the request, or the operation's own version); absent otherwise. */
    name?: string;
    comment?: string;
  } & RoleValue)[];
};
export type OrderRow = {
  order_id: number;
  instrument_id: string;
  decision_time: string;
  resolution_time: string;
  direction: "BUY" | "SELL";
  priority: number | null;
  reason: "ENTRY_NEW" | "ENTRY_ADD" | "EXIT_ALL" | "EXIT_STAGE1" | "EXIT_STAGE2" | "EXIT_STAGE3" | "EXIT_STAGE4" | "EXIT_DELISTING" | "EXIT_MARGIN_CALL" | "EXIT_MARGIN_TERM";
  status: keyof OrderCounts;
  cash_before: number | null;
  cash_after: number | null;
};
export type ContributionRow = {
  as_of: string;
  total_change: number;
  cash_adjustment: number;
  instrument_id: string;
  quantity_before: number;
  quantity_after: number;
  holding_value_change: number;
  trading_cashflow: number;
  cost: number;
  contribution: number;
};
export type HoldingRow = { as_of: string; instrument_id: string; quantity: number; price: number; market_value: number };
/** Contributions added up per instrument over the period or the filter's days. */
export type InstrumentTotalRow = {
  instrument_id: string;
  contribution: number;
  holding_value_change: number;
  trading_cashflow: number;
  cost: number;
  buys: number;
  sells: number;
  quantity_after: number;
};
/** Whose detail tables: a Preview's temporary area, or an operation's latest result. */
/** `definition` (the script the result was made from) lets the decisions name the Exit's terms by variable; an operation's own version is found by the server. */
export type ResultRef = { preview_id: string; definition?: StrategyDefinition } | { operation_id: string };
/** A BUY the session's volume bounded (quantity-engine.md §4.2a): shares before the cap, shares filled (0 when the volume did not allow one lot and the order was released), the session's unadjusted volume. */
export type VolumeLimitRow = {
  order_id: number; instrument_id: string; day: string;
  quantity_before: number; quantity_filled: number; session_volume: number; unit: number;
  /** The fill price (slippage included); null for a released row. Absent while the Service does not send it. */
  fill_price?: number | null;
};
export type DetailKind = "decisions" | "trades" | "orders" | "contributions" | "instruments" | "holdings" | "volume_limits";
export type DetailRows = { decisions: DecisionRow; trades: FillRow; orders: OrderRow; contributions: ContributionRow; instruments: InstrumentTotalRow; holdings: HoldingRow; volume_limits: VolumeLimitRow };
export type DetailFilter = { from?: string; to?: string; instrument_id?: string; status?: string; outcome?: string };
/** The order of a detail table (strategy.md §6, 並べ替え): a column of the table, the rows with no value last. trades・orders・holdings・instruments only. */
export type DetailSort = { key: string; desc?: boolean };
/** How a detail table is read besides the filter: its order, and rows a page (1〜10,000; 50 when absent). */
export type DetailReading = { sort?: DetailSort; page_rows?: number };
export type DetailPage<K extends DetailKind> = {
  preview_id: string; kind: K; page: number; page_rows: number; total: number; rows: DetailRows[K][];
  /** instruments only: the days' equity change and the cash adjustment that is no instrument's. */
  total_change?: number; cash_adjustment?: number;
  /** volume_limits only: false when the result has no such record (an older result). */
  recorded?: boolean;
};
export type InstrumentView = {
  preview_id: string;
  instrument_id: string;
  code: string | null;
  name: string | null;
  period: { from: string; to: string };
  decisions: DecisionRow[];
  decisions_truncated: boolean;
  fills: FillRow[];
  prices: { day: string; open: number; high: number; low: number; close: number }[];
  /** Days whose stored adjustment factor is not 1 (splits), within the prices' days. */
  splits: { day: string; factor: number }[];
};

/** A Preview that ended with an `error` event, or was refused before it streamed. */
export class PreviewStopped extends ApiError {
  public failure: PreviewFailure;
  /** The service omits empty lists; they are filled in here. */
  constructor(status: number, failure: Pick<PreviewFailure, "code" | "message"> & Partial<PreviewFailure>) {
    super(status, `${failure.message}（${failure.code}）`, failure.code);
    this.failure = { diagnostics: [], ...failure };
  }
}

/**
 * Runs a Preview: `onDay` receives each `day` event as it arrives; resolves with the
 * `complete` event. An `error` event, a refusal or a stream that ends without `complete`
 * rejects (EOF alone is not completion).
 */
async function streamPreview(
  body: StrategySource & StrategyConditions,
  onDay: (event: DayEvent) => void,
  signal: AbortSignal,
  onStarted?: (previewId: string) => void,
): Promise<StrategyResult> {
  const response = await reach(() => fetch("/api/strategies/preview", {
    method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body), signal,
  }));
  if (!response.ok || !response.body) {
    const value = await response.json().catch(() => null) as { error?: PreviewFailure } | null;
    if (value?.error?.code) throw new PreviewStopped(response.status, value.error);
    throw new ApiError(response.status, UNREACHABLE);
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  const handle = (line: string): StrategyResult | undefined => {
    if (!line.trim()) return undefined;
    const event = JSON.parse(line) as { event: string } & Record<string, unknown>;
    if (event.event === "started") onStarted?.(event.preview_id as string);
    else if (event.event === "day") onDay(event as unknown as DayEvent);
    else if (event.event === "complete") return event as unknown as StrategyResult;
    else if (event.event === "error") throw new PreviewStopped(event.status as number, event.error as PreviewFailure);
    return undefined;
  };
  for (;;) {
    const { value, done } = await reach(() => reader.read());
    buffer += decoder.decode(value, { stream: !done });
    const lines = buffer.split("\n");
    buffer = lines.pop() ?? "";
    for (const line of lines) {
      const complete = handle(line);
      if (complete) return complete;
    }
    if (done) {
      const complete = handle(buffer);
      if (complete) return complete;
      throw new ApiError(502, "試算が完了の通知なしに終わりました。再試算してください。", "PREVIEW_INCOMPLETE");
    }
  }
}

/** One instrument's days and trades under the Entry and Exit alone (docs/spec/strategy.md §6, preview/trace). */
export type InstrumentTrace = {
  instrument_id: string;
  code: string | null;
  name: string | null;
  period: { from: string; to: string };
  /** Columns of equal length; unknown values are null. `close` is as traded (not adjusted for splits); `adj_*` are continuous across splits. */
  days: { date: string[]; close: (number | null)[]; adj_open: (number | null)[]; adj_high: (number | null)[]; adj_low: (number | null)[]; adj_close: (number | null)[];
    adj_volume: (number | null)[]; signal: (number | null)[]; exit_signal?: (number | null)[]; condition: (boolean | null)[]; qualified: boolean[]; not_qualified?: Record<string, number> };
  threshold: number | null;
  exit_threshold?: number | null;
  /** The price levels the Filter, Entry and Exit compare against, on the adjusted axis; `values` run along `days`. */
  levels: { label: string; name: string; band: "upper" | "middle" | "lower" | null; values: (number | null)[] }[];
  /** Levels beyond those returned. */
  levels_omitted: number;
  trades: { buy_date: string; buy_price: number | null; sells: { date: string; price: number | null; all: boolean }[] }[];
  /** Only when asked (`parts: true`): the terms of the Condition (its top-level `&`) and of the Exit (its top-level `|`), each with one letter per day along `days`: `t` true, `f` false, `u` unknown, `-` not decided (the Exit of a day not held). */
  parts?: { condition: TracePart[]; exit: TracePart[]; exit_unavailable: string | null };
};
/** One term of the Condition or the Exit; in a script, `name` is the variable when the condition is a bare variable and `span` is where it is written in the script. */
export type TracePart = { text: string; days: string; name?: string | null; span?: ScriptSpan };
/** Every instrument followed alone (docs/spec/strategy.md §6, preview/overview). E: what its trades multiply the money by. */
export type InstrumentCase = { instrument_id: string; trades: number; e: number; first_entry_date: string; peak_date: string; held_at_peak: boolean };
/** A distribution as QQL `instruments` gives it (docs/spec/qql.md §2.8); `binned` marks quantiles read from bins (about 0.4% of the value wide). */
export type GradeDistribution = { count: number; mean?: number; min?: number; p05?: number; p25?: number; median?: number; p75?: number; p95?: number; max?: number; positive?: number | null; binned?: boolean };
/** The Entry and the Exit graded apart (docs/spec/qql.md §2.8, `grade`): what they measured, with no judgement. */
export type InstrumentGrade = {
  entry: {
    qualified_days: number; lit_days: number; lit_share: number | null; lit_instruments: number;
    /** The adjusted open of the next day over the signal day's close, minus 1. */
    gap: GradeDistribution;
    horizons: { h: number; return: GradeDistribution; excess: GradeDistribution; same_day_mean: number | null; max_drawdown: GradeDistribution; max_runup: GradeDistribution }[];
  };
  exit: {
    trades: { total: number; closed: number; open: number; first_stage: number };
    all_trades: { return: GradeDistribution; days: GradeDistribution; max_drawdown: GradeDistribution; max_runup: GradeDistribution };
    closed: { return: GradeDistribution; sale_over_high: GradeDistribution; after: { h: number; move: GradeDistribution }[] };
    fixed_days: { h: number; return: GradeDistribution; actual_minus: GradeDistribution }[];
    hold: { return: GradeDistribution; actual_minus: GradeDistribution };
    /** The trades with the lowest and the highest returns (`top` of each), a held one valued at the last close. */
    worst: GradeTrade[];
    best: GradeTrade[];
  };
};
export type GradeTrade = {
  instrument_id: string; buy_date: string; sale_date: string | null; buy_price: number | null; sale_price: number | null;
  return: number | null; max_drawdown: number | null; max_runup: number | null; days: number; first_stage: boolean; entry_score: number | null;
};
export type InstrumentOverview = {
  /** Only for the run that follows each instrument alone (no fee table, tax or Settings of its own). */
  grade?: InstrumentGrade;
  instruments: { qualified_at_peak: number; traded: number; never_entered: number };
  trades: { total: number; per_instrument: { mean?: number } };
  e: { above_1: number | null; distribution: { median?: number; mean?: number; p05?: number; p95?: number }; histogram: { from: number | null; to: number | null; count: number }[] } & ESides;
  worst: InstrumentCase[];
  best: InstrumentCase[];
  /** The instruments with a buy in the period, in id order (what 前・次・ランダム step through). */
  entered: string[];
  /** What to compare with: holding every instrument. */
  compare?: {
    hold: { instruments: number; above_1: number | null; distribution: OverviewDistribution };
  };
};
type OverviewDistribution = { median?: number; mean?: number; p05?: number; p95?: number };
export type OverviewRequest = StrategySource & {
  parameters: Record<string, ParamValue>;
  from: string;
  to: string;
  slippage_bps?: number;
  /** The grade of the Entry and the Exit (it costs a good part of the run again, so only when asked for). */
  grade?: boolean;
};
/** A `chart(…)` statement of the script as the checker reads it: where it is written, how it is drawn, and its series (`expanded` is the expression with the variables written out). */
export type ChartStatement = {
  span: ScriptSpan;
  pane: boolean;
  log: boolean;
  hline: number | null;
  ymin: number | null;
  ymax: number | null;
  /** How a statement of conditions is drawn, as written (`mark = filled | hollow`, `band = true | false`; null when not written). */
  mark?: "filled" | "hollow" | null;
  band?: boolean | null;
  /** `label` and `color` are the variable's `@label` and `@color` (null for none): the legend name, and a colour name or `#rrggbb`. */
  lines: ChartStatementLine[];
  bars: { name: string; span: ScriptSpan; expanded: string; label: string | null; color: string | null } | null;
};
/** A line of a `chart(…)` statement as the checker reads it. `hindsight` is set when the expression is a hindsight function (`hindsight_min(x, k)` and the like: it reads the `k` days after each day too; `expanded` is then `x`). */
export type ChartStatementLine = { name: string; span: ScriptSpan; expanded: string; label: string | null; color: string | null; hindsight?: { function: HindsightFunction; k: number } | null };
export const HINDSIGHT_FUNCTIONS = ["hindsight_min", "hindsight_max", "hindsight_is_min", "hindsight_is_max"] as const;
export type HindsightFunction = (typeof HINDSIGHT_FUNCTIONS)[number];
/** `POST /api/strategies/preview/charts`: the series of each `chart(…)` statement for one instrument, along `days` (null where unknown). A line not in a `pane` is on the price axis (split-adjusted). */
export type ChartDrawn = {
  span: ScriptSpan;
  pane: boolean;
  log: boolean;
  hline: number | null;
  ymin: number | null;
  ymax: number | null;
  lines: ChartDrawnLine[];
  bars: { name: string; label: string | null; color: string | null; values: (number | null)[] } | null;
};
/**
 * A line of a `chart(…)` statement. `kind: "number"` is a series (null where unknown); `kind: "condition"` has
 * `values` of true, false or null (unknown, never false) and is drawn as a band over the true days (`band`) and/or a
 * mark on each (`mark`: filled or hollow). Older answers have no `kind`: they are numbers.
 */
export type ChartDrawnLine = { name: string; label: string | null; color: string | null; kind?: "number" | "condition"; mark?: "filled" | "hollow" | null; band?: boolean; values: (number | boolean | null)[] };
/** `evaluated_from`: the first day the values were computed from; a line that reads more history than the period has is unknown (null) before it. */
export type InstrumentCharts = { instrument_id: string; evaluated_from: string; days: string[]; charts: ChartDrawn[] };
export type TraceRequest = OverviewRequest & { instrument_id: string; parts?: boolean };
/**
 * `POST /api/strategies/data-check`: what a Strategy reads of the data, per source (a J-Quants endpoint, or the
 * Bank of Japan's dollar-yen), beside what the Lake holds of it, the days of `period` it lacks (`gaps`), and what each
 * J-Quants plan provides and reaches (`plans`: null for a source no plan is about). Facts only: nothing here refuses a save or a run.
 */
export type DataCheck = {
  period: { from: string; to: string } | null;
  today: string;
  needs: {
    source: string;
    provider: string;
    relation: string;
    reads: string[];
    lake: { rows: number; from: string | null; to: string | null };
    gaps: { kind: "before_first_row" | "after_last_row" | "no_rows"; from: string; to: string }[];
    plans: { plan: string; provided: boolean; reaches: { from: string; to: string }; covers_period: boolean | null }[] | null;
  }[];
  plan_table: { source: string; checked_on: string; of: string };
  /** The last day of the Lake's daily bars, and how many calendar days before today it is: the system runs from this day, not from the clock's today. */
  data_last_day?: string | null;
  days_before_today?: number | null;
  /** How many diagnostics the roles had: the roles that did not check are not read. */
  unchecked_roles?: number;
};
export type InstrumentMatch = { instrument_id: string; code: string | null; name: string | null; former_names: string[] };

export const strategyApi = {
  list: () => request<{ strategies: { strategy_id: string; versions: StrategyVersion[] }[] }>("GET", "/api/strategies"),
  analyze: (definition: StrategyDefinition, signal?: AbortSignal) =>
    request<StrategyAnalysis>("POST", "/api/strategies/analyze", definition, signal),
  save: (body: StrategySaveRequest) => request<{ strategy_id: string; version: number }>("POST", "/api/strategies", body),
  /** Deletes the Strategy (a marker; nothing is removed from the disk). Refused with 409 STRATEGY_IN_USE while an operation on the daily batch uses it. */
  remove: (id: string) =>
    request<{ strategy_id: string }>("POST", `/api/strategies/${encodeURIComponent(id)}/delete`, { human_confirmed: true }),
  preview: streamPreview,
  /** The first period start that needs no history before the stored daily bars (null when none works). */
  earliest: (body: StrategySource & { parameters: Record<string, ParamValue> }, signal?: AbortSignal) =>
    request<{ from: string | null }>("POST", "/api/strategies/preview/earliest", body, signal),
  /** What the script reads of the data beside the Lake and the plans (`from`/`to` default to the days of the Lake's daily bars). */
  dataCheck: (body: StrategySource & { parameters?: Record<string, ParamValue>; from?: string; to?: string }, signal?: AbortSignal) =>
    request<DataCheck>("POST", "/api/strategies/data-check", body, signal),
  overview: (body: OverviewRequest, signal?: AbortSignal) => request<InstrumentOverview>("POST", "/api/strategies/preview/overview", body, signal),
  trace: (body: TraceRequest, signal?: AbortSignal) => request<InstrumentTrace>("POST", "/api/strategies/preview/trace", body, signal),
  /** The `chart(…)` statements of the script for one instrument over the days of a trace: drawing them does not evaluate the Strategy again. */
  charts: (body: (StrategySource & { parameters?: Record<string, ParamValue> }) & { instrument_id: string; from: string; to: string }, signal?: AbortSignal) =>
    request<InstrumentCharts>("POST", "/api/strategies/preview/charts", body, signal),
  searchInstruments: (query: string, signal?: AbortSignal) =>
    request<{ instruments: InstrumentMatch[] }>("POST", "/api/strategies/instruments/search", { query, limit: 12 }, signal),
  details: <K extends DetailKind>(result: ResultRef, kind: K, filter: DetailFilter, page: number, signal?: AbortSignal, reading: DetailReading = {}) =>
    request<DetailPage<K>>("POST", "/api/strategies/preview/details", { ...result, kind, ...filter, ...reading, page }, signal),
  instrument: (result: ResultRef, instrumentId: string, signal?: AbortSignal) =>
    request<InstrumentView>("POST", "/api/strategies/preview/instrument", { ...result, instrument_id: instrumentId }, signal),
  /** What stands on the last day of a Preview (strategy.md, 2026-11-24): the orders for the next open and the holdings, as an operation's `latest` says them. */
  latest: (previewId: string, signal?: AbortSignal) =>
    request<NonNullable<OperationDetail["latest"]> & { preview_id: string }>("POST", "/api/strategies/preview/latest", { preview_id: previewId }, signal),
};

// Operations: a Strategy version run every day on an account.

export type OpenOrder = {
  order_id: number;
  instrument_id: string;
  decision_time: string;
  direction: "BUY" | "SELL";
  reason: OrderRow["reason"];
  rank: number | null;
  estimated_quantity: number | null;
  estimated_price: number | null;
};
export type OpenHolding = {
  instrument_id: string;
  quantity: number;
  price: number;
  market_value: number;
  bars_held: number;
  entry_price: number;
  first_entry_price: number;
  high_since_entry: number;
  stage: number;
};
export type Restated = {
  day: string;
  recorded_equity: number;
  recorded_cash: number;
  equity: number | null;
  cash: number | null;
  holdings_differ: boolean;
};
export type JournalEntry = {
  day: string;
  recorded_at: string;
  build_id: string;
  view: number;
  cash: number;
  equity: number;
  holdings: OpenHolding[];
  fills: FillRow[];
  next_orders: OpenOrder[];
  restated: Restated | null;
};
export type OperationAccount = { kind: "virtual" | "real" | "bound"; account_id: string | null; label: string; initial_cash?: string };
/** One line of a bound operation's ledger (live.md §3): an order's state is its client_id's last line. */
export type LedgerRow = {
  n: number; at: string;
  kind: "PROPOSED" | "SENT" | "FILLED" | "UNFILLED" | "REJECTED" | "SKIPPED" | "UNKNOWN";
  decision_day: string; client_id: string; instrument_id: string; side: "BUY" | "SELL"; quantity: number;
  computed_quantity?: number; reference_price?: number; rank?: number; note?: string; price?: string; fee?: string; reason?: string;
};
/** What a bound operation really holds by its ledger alone. */
export type LedgerBook = { held: Record<string, number>; cash: number; fills: number };
export type OperationState = "RUNNING" | "WAITING" | "STOPPED" | "PAUSED";
/** The effective budget with every material of its formula; amounts are decimal strings. */
export type EffectiveBudget = {
  as_of_day: string;
  operation_cash: string;
  held_cost: string;
  usable: string;
  account_available: string | null;
  account_available_source: { method: "declared" | "auto" | "ledger" | null; read_at: string | null };
  earlier_in_order: string;
  effective: string;
  smaller_side: "operation" | "account" | "equal" | "unknown";
};
export type SettingsHistoryRow = {
  n: number;
  at: string;
  effective_from: string;
  /** A field's `[before, after]`; `parameters` holds one `[before, after]` per name. */
  changes: Record<string, unknown>;
  /** `created`: the change written when the operation was made (it follows its Strategy from its first day). */
  source: "manual" | "rule" | "created";
  memo?: string | null;
  rule?: { name: string; version: number | string; inputs: unknown };
};
export type OperationSummary = {
  operation_id: string;
  name: string | null;
  strategy_id: string;
  version: number;
  strategy_name: string;
  parameters: Record<string, ParamValue>;
  from: string;
  account: OperationAccount;
  batch_enabled: boolean;
  stopped_at: string | null;
  can_resume: boolean;
  budget_jpy: string;
  reinvest: boolean;
  priority: number;
  settings_version: number;
  /** Whether it follows its Strategy's latest version (`version` is the one in force; absent in an answer made before it was told). */
  follow?: boolean;
  /** The newer version it waits for: it could not be switched to, and the one in force goes on. */
  wanted_version?: number | null;
  provider?: Provider;
  commission_rate: number;
  slippage_bps: number;
  /** `max_positions`: the holding limit the operation was created with (null for none; absent in a record written before it was kept). */
  settings: Settings & { budget_follows_cash?: boolean; max_positions?: number | null; position_budget?: number };
  /** Not in the contract's list; the detail's chart marks this day when it is given. */
  created_at?: string;
};
/** What an operation tells of its stops (docs/spec/operations.md §4): facts from its own records, no verdict. */
export type OperationNotice = {
  operation_id: string;
  /** The stop of the latest advance, when it did not reach the last day. */
  stop: {
    day: string | null;
    code: string;
    message: string;
    in_decision: boolean;
    last_success_day: string | null;
    at: string;
    /** One fixed line per code: what to check by hand next. */
    next_check: string;
  } | null;
  /** Days that went on without BUYs after a stop of their decision, oldest first. */
  degraded: { day: string; code: string; message: string }[];
};
export type OperationRow = OperationSummary & {
  effective: EffectiveBudget;
  notice?: OperationNotice | null;
  book: { cash: string; holdings_value: string; equity: string; day: string } | null;
  last: { day: string; equity: string; cash: string; holdings: number; next_orders: number; restated: Restated | null } | null;
  state: OperationState;
};
export type OperationDetail = OperationRow & {
  journal: JournalEntry[];
  /** The first recorded day the latest run no longer reproduces (a run to a day already recorded adds no line to say it on). */
  restated: Restated | null;
  latest: {
    decision_start: string;
    decision_end: string;
    result: StrategyResult["result"];
    counts: StrategyResult["counts"];
    decisions: StrategyResult["decisions"];
    open_orders: OpenOrder[];
    open_holdings: OpenHolding[];
    trades?: TradeTotals | null;
  } | null;
  settings_history: SettingsHistoryRow[];
  /** A bound operation's ledger and what it holds by it (absent for a virtual one). */
  ledger?: LedgerRow[];
  ledger_book?: LedgerBook;
  /** The Strategy version of each judgment day, oldest first (one row for an operation that never switched). */
  versions?: OperationVersionRow[];
};
/** `follow`: switched to a newer version; `fallback`: the newer `wanted_version` could not run (`message` says why) and `version` goes on. */
export type OperationVersionRow = {
  n: number;
  from: string;
  version: number;
  source: "created" | "follow" | "manual" | "fallback" | "migration";
  saved_at?: string | null;
  wanted_version?: number | null;
  code?: string | null;
  message?: string | null;
};
export type OperationCreate = {
  strategy_id: string;
  version: number;
  parameters: Record<string, ParamValue>;
  from: string;
  name?: string;
  /** A virtual account of its own, or a QRP account bound to a provider's (live.md §3: stage 3 or more, JPY). */
  account: { kind: "virtual"; initial_cash: string } | { kind: "bound"; account_id: string };
  budget_jpy: string;
  reinvest: boolean;
  batch_enabled: boolean;
  provider?: Provider;
  commission_rate: number;
  slippage_bps: number;
  /** Always named: the Settings' values are only what the fields start with. */
  minimum_purchasable_lots: number;
  target_gross_budget_jpy: number;
  budget_follows_cash: boolean;
  /** The holding limit (null for none): always named. */
  max_positions: number | null;
  /** The most one instrument may cost, in yen (null for none): always named. */
  position_budget: number | null;
  /** Whether it follows the Strategy's latest version from its first day (else it stays on `version`): always named. */
  follow: boolean;
};
/** Only the fields to change; the change is appended to the history and takes effect on the next decision day. */
/** `follow`: whether the operation follows its Strategy's latest version from the next judgment day. */
export type OperationSettingsChange = { budget_jpy?: string; reinvest?: boolean; batch_enabled?: boolean; priority?: number; follow?: boolean; memo?: string };

/** What switching an operation to its Strategy's latest saved content would do to the parameter values it holds (nothing is written). */
export type OperationSwitchCheck = {
  operation_id: string;
  version: number;
  latest_version: number;
  saved_at: string | null;
  /** Whether a newer content was saved. */
  newer: boolean;
  runnable: boolean | null;
  code: string | null;
  message: string | null;
  carried: { name: string; value: ParamValue }[];
  /** Used by the content in force and not declared by the new one: they stop having any effect. */
  dropped: { name: string; value: ParamValue }[];
  /** Newly declared, with the declared default. */
  filled: { name: string; value: ParamValue }[];
  /** A following operation waits for a person because values are dropped. */
  needs_approval: boolean;
};

/** An order of the live report (`GET /api/live-report`): a buy or a sell of the next open, by the operation's last record. */
export type ReportOrder = { order_id: number; instrument_id: string; rank: number | null; estimated_quantity: number | null; estimated_price: number | null; reason: OrderRow["reason"] };
/** A fact to look at (docs/spec/operations.md 「レポートの読み口」): numbers only, no verdict. */
export type ReportNotice =
  | { kind: "DATA_BEHIND"; data_last_day: string; today: string; calendar_days: number; sessions: number }
  | { kind: "OPERATION_STOPPED"; operation_id: string; day: string; code: string; message: string; last_success_day?: string | null; next_check?: string | null }
  | { kind: "OPERATION_DEGRADED"; operation_id: string; days: number; first_day: string; last_day: string; last_code?: string }
  | { kind: "OPERATION_NOT_CURRENT"; operation_id: string; decision_day: string | null; data_last_day: string | null }
  | { kind: "ORDER_WITHOUT_ESTIMATE"; operation_id: string; order_id: number; instrument_id: string; direction: "BUY" | "SELL"; reason: string; estimated_quantity: number | null; estimated_price: number | null }
  | { kind: "LEDGER_CONVERSIONS_UNREADABLE"; operation_id: string; message: string }
  | { kind: string; operation_id?: string };
export type ReportOperation = {
  operation_id: string; name: string | null; strategy_id: string; strategy_name: string;
  account: { kind: string; account_id: string | null; label: string };
  decision_day: string | null; current: boolean;
  execution: { kind: string; session: { day: string | null; estimated: boolean } } | null;
  buys: ReportOrder[] | null; sells: ReportOrder[] | null;
  holdings: { instrument_id: string; quantity: number; bars_held: number; entry_price: number; price: number }[] | null;
};
/** `GET /api/live-report`: the report's operations and facts in one read (records only, nothing computed again). */
export type LiveReportData = {
  frame: { data_last_day: string | null; today: string; calendar_days_behind: number | null; generated_at: string };
  operations: ReportOperation[];
  notices: ReportNotice[];
};
/** A position of `GET /api/fx/book` (live.md §7): who opened it, who watches for its end, and how it closed. Prices and sizes are decimal texts. */
export type FxBookPosition = {
  position: string; pair: string; side: "BUY" | "SELL" | null; size: string | null; closed_size: string;
  opened_at: number | null; closed_at: number | null; open_price: string | null; close_price: string | null; pips: string | null; realized_pnl: string | null;
  origin: "auto" | "manual" | "outside"; keeper: "strategy" | "person" | null; strategy: { id: string; version: number } | null;
  closes: { at: number | null; size: string; price: string; by: FxCloseBy; realized_pnl: string | null }[];
  closed_by: FxCloseBy | null;
};
export type FxCloseBy = "RULE" | "PERSON" | "RESTING" | "OUTSIDE";
export type FxBook = {
  account: string; from: number; to: number;
  /** Each binding as it stands: `auto` when this account's mark is on it (since it was marked), else `manual`. */
  bindings: { pair: string; strategy: { id: string; version: number }; signal: boolean; mode: "auto" | "manual"; since: number | null }[];
  positions: FxBookPosition[];
  /** The last fill noted in either ledger: what came after is not here (the positions held now are `GET /api/fx/positions`). */
  fills_noted_at: number | null; as_of: number;
};
export const liveReportApi = { get: (signal?: AbortSignal) => request<LiveReportData>("GET", "/api/live-report", undefined, signal) };

export const operationApi = {
  list: () => request<{ operations: OperationRow[] }>("GET", "/api/operations"),
  get: (id: string) => request<OperationDetail>("GET", `/api/operations/${encodeURIComponent(id)}`),
  create: (body: OperationCreate) => request<OperationDetail>("POST", "/api/operations", { ...body, human_confirmed: true }),
  settings: (id: string, change: OperationSettingsChange) =>
    request<OperationDetail>("POST", `/api/operations/${encodeURIComponent(id)}/settings`, { ...change, human_confirmed: true }),
  switchCheck: (id: string) => request<OperationSwitchCheck>("POST", `/api/operations/${encodeURIComponent(id)}/switch/check`, {}),
  /** Switches to the latest saved content from the next judgment day; `parameters` gives values to its names. */
  switch: (id: string, parameters: Record<string, ParamValue>) =>
    request<OperationDetail>("POST", `/api/operations/${encodeURIComponent(id)}/switch`, { parameters, human_confirmed: true }),
  /** One-way for a virtual account (the same as `batch_enabled: false`). */
  stop: (id: string) => request<OperationDetail>("POST", `/api/operations/${encodeURIComponent(id)}/stop`, { human_confirmed: true }),
  /** A marker; refused with 409 OPERATION_ACTIVE while the operation is on the daily batch. */
  delete: (id: string) => request<{ deleted: string }>("POST", `/api/operations/${encodeURIComponent(id)}/delete`, { human_confirmed: true }),
};

/** `POST /api/earnings-calendar`: the announced dates of the results (fins/earnings-date) in a window, as the latest `fins` rows of the Lake's last day hold them. Facts only. */
export type EarningsQuarter = "1q" | "2q" | "3q" | "fy";
export type EarningsEvent = {
  instrument_id: string; code: string | null; name: string | null; quarter: EarningsQuarter;
  /** YYYY-MM-DD. */
  date: string;
  /** Trading days from the Lake's last day by the rule calendar; null outside it. */
  sessions_until: number | null;
  listed_on_last_day: boolean;
};
export type EarningsCalendar = {
  /** All null while there are no daily bars yet (nothing to count the days from). */
  today: string; data_last_day: string | null; days_before_today: number | null; from: string | null; to: string | null;
  events: EarningsEvent[]; unknown_instruments: string[];
};
export const earningsApi = {
  /** `from`/`to` default to the last day and 31 days after it; `instruments` (ids or codes) narrows, omitted means every instrument. */
  calendar: (body: { from?: string; to?: string; instruments?: string[] } = {}, signal?: AbortSignal) =>
    request<EarningsCalendar>("POST", "/api/earnings-calendar", body, signal),
};

// Practice (docs/spec/practice.md): choosing among a Strategy's purchase candidates day by day.

export type PracticeFinished = { finished_at: string; end_day: string };
export type PracticeSummary = {
  practice_id: string;
  name: string;
  strategy_id: string;
  strategy_saved_at: string;
  parameters: Record<string, ParamValue>;
  from: string;
  to: string;
  initial_cash: string;
  provider: Provider;
  commission_rate: number;
  slippage_bps: number;
  blind: boolean;
  repeat: boolean;
  created_at: string;
  finished: PracticeFinished | null;
};
export type PracticeRow = PracticeSummary & { decided_days: number };
export type PracticeRecord =
  /** `shown` is every candidate of the day; the ones without a `choices` entry were not asked about (not passed). */
  | { kind: "decision"; day: string; shown?: { instrument_id: string; rank: number }[]; choices: { instrument_id: string; choice: "buy" | "pass"; reason?: string }[] }
  | { kind: "stand_aside"; day: string; days: number | null; reason?: string }
  | { kind: "resume"; day: string };
export type PracticeCandidate = {
  instrument_id: string;
  rank: number;
  /** Yen as a decimal string; null when the close is not a price. */
  lot_cost: string | null;
  /** The closes on `question.days` (null without a bar that day). */
  closes: (number | null)[] | null;
  /** The split-adjusted open, high, low and close on `question.days` (null without a bar that day); the candles of the chart. */
  bars?: ([number, number, number, number] | null)[] | null;
  /** The split-adjusted volume in shares on `question.days` (null without a bar that day or with an unknown volume, never 0 in its place). */
  volumes?: (number | null)[] | null;
  /** The look of the recent moves at the question's day; null when it cannot be told. */
  shape: PracticeShape | null;
};
/** Levels (-3..3) of the last three bars of a day (`d`), a week (`f`) and about a month (`m`),
 * oldest first, rounded by the stop width; `returns` are the bars' changes as ratios. */
export type PracticeShape = {
  stop_width: number;
  d: number[]; f: number[]; m: number[];
  returns: { d: number[]; f: number[]; m: number[] };
};
export type PracticeQuestion = {
  decision: string;
  cash: string;
  free_slots: number | null;
  holdings: number;
  /** The held instruments whose Exit holds on `decision`: sold at the next session's open, counted free in `free_slots`. */
  selling?: string[];
  /** The session before `decision`, when the practice has run on it. */
  previous_day: string | null;
  /** The sessions drawn, the last being `decision`; nothing after it. */
  days: string[];
  /** The market's equal-weight index on `days` (null where it is not valued). */
  market: (number | null)[] | null;
  candidates: PracticeCandidate[];
};
export type PracticeShadowHolding = {
  instrument_id: string;
  rank: number;
  passed_day: string;
  buy_day: string;
  state: "open" | "closed";
  sell_day: string | null;
  return: number | null;
};
/** The candidates passed over so far, followed as if bought, up to `day` (the day asked about; null once every day is decided). */
export type PracticeShadow = { day: string | null; truncated: number; holdings: PracticeShadowHolding[] };
export type PracticeState = {
  state: "question" | "complete";
  question?: PracticeQuestion;
  /** With `complete`: what became of the Strategy's signals over the days run, by outcome code. */
  outcomes?: Record<string, number>;
  unmatched: { day: string; instrument_id: string }[];
};
export type PracticeDetail = PracticeSummary & { records: PracticeRecord[]; next?: PracticeState };
export type PracticeResult = PracticeSummary & {
  summary: {
    decision_start: string;
    decision_end: string;
    result: Omit<StrategyResult["result"], "equity_curve">;
    counts: StrategyResult["counts"];
    decisions: StrategyResult["decisions"];
    trades?: TradeTotals | null;
  };
};
export type PracticeCompared = { result: PracticeResult["summary"]["result"]; fills: number; trades?: TradeTotals | null };
export type PracticeDivergence =
  | { kind: "decision"; day: string; shown: number; bought: number; unshown?: number; passed: { instrument_id: string; rank: number | null; reason: string | null }[] }
  | { kind: "stand_aside"; day: string; days: number | null; reason: string | null }
  | { kind: "resume"; day: string };
/** A finished practice beside the same period run fully automatically. */
export type PracticeComparison = {
  practice_id: string;
  end_day: string;
  first_divergence: string | null;
  human: PracticeCompared;
  auto: PracticeCompared;
  human_curve: { as_of: string; equity: number }[];
  auto_curve: { as_of: string; equity: number }[];
  divergences: PracticeDivergence[];
};
export type PracticeAnswer = {
  day: string;
  instrument_id: string;
  rank: number;
  choice: "buy" | "pass";
  reason: string | null;
  status: "closed" | "open" | "held_before" | "not_bought";
  buy_day: string | null;
  sell_day: string | null;
  return: number | null;
};
export type PracticeAnswerSide = { candidates: number; sold: number; wins: number; mean_return: number | null };
/** What each candidate shown became had it been bought (read after the practice's end day). */
export type PracticeAnswers = { practice_id: string; answers: PracticeAnswer[]; bought: PracticeAnswerSide; passed: PracticeAnswerSide; unshown?: number };
/** What the candidates chosen to buy become in the engine's allocation, before the open (`/estimate`). */
export type PracticeEstimate = {
  day: string;
  free_slots: number | null;
  /** How many of the chosen buys would be ordered with shares. */
  ordered: number;
  /** Whether the orders fill the free slots: the person may go to the confirmation without answering the rest. */
  filled: boolean;
  buys: { instrument_id: string; rank: number; ordered: boolean; quantity: number | null; price: number | null; outcome: string | null }[];
};
export type PracticeCreate = {
  strategy_id: string;
  from: string;
  to: string;
  parameters: Record<string, ParamValue>;
  initial_cash: string;
  provider?: Provider;
  commission_rate: number;
  slippage_bps: number;
  blind: boolean;
  /** Always named: the Settings' values are only what the fields start with. */
  minimum_purchasable_lots: number;
  target_gross_budget_jpy: number;
  budget_follows_cash: boolean;
  /** The holding limit (null for none): always named. */
  max_positions: number | null;
};
/**
 * The answer to a day, short: the first `answered` candidates of the purchase order, of which `buys` are bought (the rest are
 * passed), with the reasons by instrument. A day can have thousands of candidates, and a request has a size limit (64KB), so
 * the passes are not listed.
 */
export type PracticeAnswerBody = { answered: number; buys: string[]; reasons?: Record<string, string> };

const practicePath = (id: string, tail = "") => `/api/practices/${encodeURIComponent(id)}${tail}`;
export const practiceApi = {
  list: () => request<{ practices: PracticeRow[] }>("GET", "/api/practices"),
  get: (id: string) => request<PracticeDetail>("GET", practicePath(id)),
  create: (body: PracticeCreate) => request<PracticeDetail>("POST", "/api/practices", { ...body, human_confirmed: true }),
  question: (id: string) => request<PracticeState>("GET", practicePath(id, "/question")),
  estimate: (id: string, day: string, buys: string[]) =>
    request<PracticeEstimate>("POST", practicePath(id, "/estimate"), { day, buys }),
  decide: (id: string, day: string, answer: PracticeAnswerBody) =>
    request<PracticeState>("POST", practicePath(id, "/decide"), { day, ...answer, human_confirmed: true }),
  standAside: (id: string, day: string, days: number | null, reason?: string) =>
    request<PracticeState>("POST", practicePath(id, "/stand-aside"), { day, days, ...(reason && { reason }), human_confirmed: true }),
  resume: (id: string, day: string) => request<PracticeState>("POST", practicePath(id, "/resume"), { day, human_confirmed: true }),
  result: (id: string) => request<PracticeResult>("GET", practicePath(id, "/result")),
  shadow: (id: string) => request<PracticeShadow>("GET", practicePath(id, "/shadow")),
  answers: (id: string) => request<PracticeAnswers>("GET", practicePath(id, "/answers")),
  comparison: (id: string) => request<PracticeComparison>("GET", practicePath(id, "/comparison")),
  finish: (id: string, endDay?: string) =>
    request<PracticeResult>("POST", practicePath(id, "/finish"), { ...(endDay && { end_day: endDay }), human_confirmed: true }),
  delete: (id: string) => request<{ deleted: string }>("POST", practicePath(id, "/delete"), { human_confirmed: true }),
};

// Live accounts (docs/spec/live.md).

/** A QRP account bound to one real account of a provider, in one currency, with the budget QRP allots to it. */
export type AccountStage = 0 | 1 | 2 | 3 | 4;
export type BoundAccount = {
  account_id: string; version: number; name: string;
  provider: string;
  /** The provider's own account string; empty for the logged-in account the provider cannot name. */
  account: string;
  currency: string;
  label?: string; env?: ProviderEnv;
  /** Whether the account holds a buy and a sell of one pair at once (read by the manual currency orders only). */
  hedging?: boolean;
  /** Whether an AI in the browser may send this account's currency orders (WebMCP); set at this machine's screen only. */
  ai_trading?: boolean;
  /** 0 code only, 1 read, 2 one order approved by hand, 3 the day's orders confirmed then sent, 4 sent without a confirmation (2–4: a provider's PAPER account only). */
  stage: AccountStage;
  /** The QRP budget in `currency` (a decimal string); absent: not allotted. */
  budget?: string;
  consent_at: string; saved_at: string;
};
/** An account saved before providers: moomoo through OpenD directly (read only). */
export type DirectAccount = {
  account_id: string; version: number; name: string; broker: "MOOMOO" | "TACHIBANA" | "IB";
  host: string; port: number; account_type: string; broker_account_id?: number; mode: "READ_ONLY" | "CONFIRM"; saved_at: string;
};
export type LiveAccount = BoundAccount | DirectAccount;
export const isBound = (a: LiveAccount): a is BoundAccount => "provider" in a;
export type AccountCheck = { account_id: string; buying_power: string; cash: string | null; holdings: { instrument: string; shares: number }[] };

export const accountApi = {
  list: () => request<{ accounts: LiveAccount[] }>("GET", "/api/accounts"),
  /** Binds the real account (as the provider lists it) in one currency. The pressing of the button is the agreement to read it. */
  bind: (body: { name: string; provider: string; account: string; currency: string; stage: 0 | 1; budget: string | null }) =>
    request<{ account: BoundAccount }>("POST", "/api/accounts", { ...body, human_confirmed: true }),
  /** The next version with a new name, stage or budget (`null` budget: not allotted). The binding itself cannot change. */
  update: (id: string, body: { name?: string; stage?: AccountStage; budget?: string | null; hedging?: boolean; ai_trading?: boolean }) =>
    request<{ account: BoundAccount }>("POST", `/api/accounts/${encodeURIComponent(id)}`, { ...body, human_confirmed: true }),
  /** Reads the real account's balance and positions through the provider; stored nowhere. */
  real: (id: string) => request<ProviderRead>("POST", `/api/accounts/${encodeURIComponent(id)}/real`, {}),
  check: (id: string) => request<AccountCheck>("POST", `/api/accounts/${encodeURIComponent(id)}/check`, { human_confirmed: true }),
  /** The latest decision day's proposals of the operations bound to the account, by instrument and side (live.md §3). */
  proposals: (id: string, signal?: AbortSignal) => request<AccountProposals>("GET", `/api/accounts/${encodeURIComponent(id)}/proposals`, undefined, signal),
  /** 保留・見送り (or back to sending) for every operation's BUY of the instrument; answers the proposals read again. */
  choose: (id: string, body: { decision_day: string; instrument_id: string; choice: ProposalChoice }) =>
    request<AccountProposals>("POST", `/api/accounts/${encodeURIComponent(id)}/proposals/choice`, { ...body, human_confirmed: true }),
  /** 朝の送信: the last night's proposals as market orders at the open, through the provider (live.md §3; a PAPER account at stage 3 or more). */
  send: (id: string) => request<SentProposals>("POST", `/api/accounts/${encodeURIComponent(id)}/proposals/send`, { human_confirmed: true }),
  /** 約定の取り込み: the sent orders checked against the provider's records, and the ledger's holdings beside the account's (live.md §3). */
  settle: (id: string) => request<SettledProposals>("POST", `/api/accounts/${encodeURIComponent(id)}/proposals/settle`, {}),
};
/** What one call of 約定の取り込み did: the orders it looked at, and where the ledger and the account hold differently. */
export type SettledProposals = {
  account_id: string;
  orders: (SentProposals["orders"][number] & { filled?: { quantity: number; price: string | number; fee?: string | number } })[];
  /** `account` is negative for a short position (the account sold more than it held). */
  holdings?: { as_of: string | null; differences: { instrument_id: string; ledger: number; account: number }[]; unreadable_positions: number };
  /** Why `holdings` is left out: the data to convert the ledgers' shares by could not be read (CONVERSIONS_UNREADABLE). */
  holdings_unavailable?: { code: string; message: string };
};
/** What one call of 朝の送信 did: only the orders it handled, each in its state after it. */
export type SentProposals = {
  account_id: string; decision_day: string | null;
  orders: { operation_id: string; client_id: string; instrument_id: string; side: "BUY" | "SELL"; quantity: number; state: LedgerRow["kind"]; reason?: string | null }[];
};
export type ProposalChoice = "SEND" | "HOLD_OVER" | "PASS";
export type ProposalOrder = {
  operation_id: string; client_id: string; quantity: number; computed_quantity?: number | null; reference_price?: number | null;
  rank?: number | null; note?: string | null; state: LedgerRow["kind"]; reason?: string | null;
};
export type ProposalBundle = {
  instrument_id: string; side: "BUY" | "SELL"; quantity: number;
  /** BUY only: what is chosen (MIXED when the operations differ); null once sending has begun or for a SELL. */
  choice: ProposalChoice | "MIXED" | null;
  held_over_days: number;
  /** BUY only: the decision day's traded volume in shares (null when the data have none). */
  session_volume?: number | null;
  orders: ProposalOrder[];
};
export type AccountProposals = {
  account_id: string; decision_day: string | null;
  operations: { operation_id: string; strategy_id: string; name: string | null; decision_day: string | null; current: boolean;
    /** The first recorded day the latest night no longer reproduces (null when none): its proposals are the new computation with the ledger's holdings put on it. */
    restated?: Restated | null;
    /** The instruments the ledger (converted across splits and consolidations) holds more of than the latest computation (empty when none or before the first night); null when the data to convert by could not be read and nothing was compared. */
    ledger_over?: { instrument_id: string; held_quantity: number; computed_quantity: number }[] | null;
    /** Why `ledger_over` is null (as the settle's `holdings_unavailable`). */
    ledger_over_unavailable?: { code: string; message: string } | null }[];
  instruments: ProposalBundle[];
};

// Notification channels of the daily report.

export type NotifyChannel = "line" | "mail";
export type NotifyState = Record<NotifyChannel, Credential>;
export type MailSettings = { host: string; port: number; username: string; password: string; from: string; to: string };


// The ledger of known approximations and conventions (`GET /api/rules`, runtime.md §1.2; known-limits.md).

export type RuleStatus = "未対応" | "対応中" | "対応済み" | "受け入れ" | "未確認" | "現行";
export type RuleScope = "Backtest" | "Paper" | "Live" | "QQL" | "データ" | "全体";
/** A warning a row points to: `name` is null for a planned warning without a name yet; `planned` ones are not in the screens. */
export type RuleWarning = { name: string | null; note: string | null; planned: boolean };
/** One row. Sentences are as written in the document (the 【事実】【推測】【未確認】 labels stay inside); an item the row does not have is absent. */
export type RuleRow = {
  id: string;
  kind: "approximation" | "convention";
  title: string;
  status: RuleStatus;
  status_note?: string;
  scope: RuleScope[];
  scope_note?: string;
  engine: string;
  reality?: string;
  direction?: string;
  measurement?: string;
  sources: string;
  warnings: RuleWarning[];
};
export type Rules = { version: string; title: string; intro: string; rows: RuleRow[] };

export const rulesApi = {
  get: () => request<Rules>("GET", "/api/rules"),
};

/** How an AI client registers `qrp mcp --read-only` for this home (`GET /api/mcp`). */
export type McpConfig = { command: string; args: string[]; env: Record<string, string>; stable: boolean };

export const mcpApi = {
  config: () => request<McpConfig>("GET", "/api/mcp"),
};

/** Providers of accounts and market data (`/api/providers*`, docs/spec/provider.md §10). Facts only; this machine only (not LAN, remote entry, MCP). */
export type ProviderApproval = "UNAPPROVED" | "CHANGED" | "APPROVED";
export type ProviderState = "DISABLED" | "CONNECTING" | "HANDSHAKING" | "READY" | "RECONNECTING" | "ATTENTION" | "FAILED" | "STOPPED";
export type ProviderParam = {
  name: string;
  label: string;
  kind: "text" | "host" | "port" | "int" | "choice" | "secret";
  required: boolean;
  /** A secret the provider runs without (gmo-fx 0.7.1: the market needs no key, only its account and orders do). `required` is false then. */
  optional?: boolean;
  default?: string | null;
  choices?: string[];
};
export type ProviderLayer = { up: boolean; since?: string | null; reason?: string | null; planned?: boolean; needs_human?: boolean };
export type ProviderConnection = {
  state: ProviderState;
  since: string;
  last_rx_at?: string;
  /** `message` is the provider's own words (may be English); the screen says the code in Japanese. */
  reason?: { code: string; message: string };
  needs_human?: boolean;
  retryable?: boolean;
  protocol?: string;
  instance?: { id: string; started_at: string };
  clock_skew_s?: number;
  layers?: Record<string, ProviderLayer>;
};
export type ProviderCheck = {
  at: string;
  ok: boolean;
  steps: { name: string; ok: boolean; ms: number; detail?: string | null }[];
  stderr_head?: string[];
};
export type ProviderSpec = {
  capabilities: string[];
  markets: string[];
  connection?: Record<string, unknown> | null;
  terms?: { summary?: string; source?: string } | null;
  limits?: unknown;
};
/** What the approval allows besides the connection: the steps that put things in place and the command that starts the provider when it is absent (provider.md §10.1). `null` when the declaration has neither. */
export type ProviderPlan = {
  install: (
    | { kind: "files"; from: string; to: string }
    | { kind: "venv"; python: string; index: string; packages: { name: string; version: string; sha256: string[]; size_bytes?: number | null; /** Built here from the fixed sdist (no wheel is published): its setup.py runs on this PC. */ source?: boolean }[] }
    | { kind: "check" }
  )[];
  auto_start?: { command?: string[] | null; wait_s?: number | null } | null;
};
/** The last `install`: the declaration it was done for and what each step did. */
export type ProviderInstall = { declaration: string; at: string; steps: { kind: string; ok: boolean; detail: string }[] };
/** One line of `doctor`: a fact found, not found, or not known. */
export type DoctorItem = { item: string; result: "found" | "missing" | "unknown"; fact: string };
export type ProviderDoctor = { name: string; at: string; items: DoctorItem[] };
export type ProviderItem = {
  name: string;
  /** The declaration says its values are invented (provider.md §10, `synthetic`): shown as 「（合成）」 wherever its name is. */
  synthetic?: boolean;
  origin: "bundled" | "user";
  version: string;
  protocol: { min: string; max: string };
  approval: ProviderApproval;
  fingerprint: string;
  approved_fingerprint?: string | null;
  /** The approval came over from the version before (a bundled provider whose declaration differs only in its version); null when approved by hand. */
  approval_carried?: { from_version: string | null; at: string } | null;
  launch: { mode: "spawn"; command?: string[] | null } | { mode: "attach"; endpoint: { kind: "uds" | "tcp"; path?: string; host?: string; port?: number; cert_fingerprint?: string } };
  needs?: string[];
  /** The hosts the declaration says the provider talks to (null: it does not say; empty: none). Not enforced. */
  hosts?: string[] | null;
  spec?: ProviderSpec | null;
  verified_on_real_account: boolean;
  params: ProviderParam[];
  /** Never holds a secret's value. */
  values: Record<string, string>;
  /** For each `kind: "secret"` param, whether a value is set; the value itself is never shown back (provider.md §10.1). */
  secrets?: Record<string, boolean>;
  /** The saved secrets cannot be opened on this machine: they are to be entered again. */
  secrets_locked?: boolean;
  /** The secrets file can be read by others than the user, so it is not used: to be entered again. */
  secrets_not_private?: boolean;
  missing_params?: string[];
  connection: ProviderConnection;
  last_check?: ProviderCheck | null;
  /** Whether the declared `install` was done for the approved declaration; `null` (or absent) when the provider declares none. */
  prepared?: boolean | null;
  install?: ProviderInstall | null;
  plan?: ProviderPlan | null;
};
/** A history dataset a provider declares (`POST /api/providers/{名前}/history` `{}`, provider.md §3.3). */
export type HistoryStorable = { value: string; conditions?: string[] };
export type HistoryDataset = {
  market: string; id: string; class?: string; symbols: string[]; storable: HistoryStorable;
  granularity?: Record<string, { from?: string | null; max_span_s?: number | null }>;
  relation?: string; not_used?: { code: string; fact: string };
};
/** The plan of one symbol's period (read only). `terms_confirmed`: the person already confirmed these conditions for this symbol. */
export type HistoryPlan = {
  relation: string; from: string; to: string; calls: number; seconds: number; storable: HistoryStorable;
  stored_through?: string | null; terms_confirmed: boolean;
};
/** One batch of the fetch; the caller repeats it from `through` until `done`. Counts and times only. */
export type HistoryBatch = { calls: number; rows: number; view?: number | null; through: string; done: boolean; waiting_final?: boolean };
export type HistoryAsk = { market: string; id: string; symbol: string; from?: string; to?: string };
export type ProviderList = { providers: ProviderItem[]; issues?: { path?: string; message: string }[]; found_new?: string[] };

/** A bad connection value: the screen puts `message` under the field named `param`. */
export class ProviderParamError extends ApiError {
  constructor(status: number, message: string, public param: string, public detail: string) {
    super(status, message, "PROVIDER_PARAM_INVALID");
  }
}

export const providerApi = {
  list: () => request<ProviderList>("GET", "/api/providers").then(r => ({ ...r, providers: r.providers ?? [] })),
  rescan: () => request<ProviderList>("POST", "/api/providers/rescan", {}),
  approve: (name: string, fingerprint: string) =>
    request<ProviderItem>("POST", `/api/providers/${encodeURIComponent(name)}/approve`, { fingerprint, human_confirmed: true }),
  /** A secret left out keeps its value, `null` deletes it, a string replaces it. */
  saveSettings: (name: string, values: Record<string, string | null>) =>
    request<ProviderItem>("POST", `/api/providers/${encodeURIComponent(name)}/settings`, { values }).catch(error => {
      const details = error instanceof ApiError ? error.details as { param?: string; message?: string } | undefined : undefined;
      throw error instanceof ApiError && details?.param ? new ProviderParamError(error.status, error.message, details.param, details.message ?? "") : error;
    }),
  check: (name: string) => request<ProviderItem>("POST", `/api/providers/${encodeURIComponent(name)}/check`, {}),
  /** Puts the declared files and runs the declared steps, after the approval (the press of the button is the human's confirmation). Safe to repeat. */
  install: (name: string) => request<ProviderItem>("POST", `/api/providers/${encodeURIComponent(name)}/install`, { human_confirmed: true }),
  /** Connects (and starts the provider when it is absent and its declaration says how). */
  start: (name: string) => request<ProviderItem>("POST", `/api/providers/${encodeURIComponent(name)}/start`, { human_confirmed: true }),
  /** Closes the connection and does not connect again until `start`; the provider itself is not killed. */
  stop: (name: string) => request<ProviderItem>("POST", `/api/providers/${encodeURIComponent(name)}/stop`, {}),
  /** One line per item, each a fact found, not found or not known. Reads only. */
  historyList: (name: string) => request<{ datasets: HistoryDataset[] }>("POST", `/api/providers/${encodeURIComponent(name)}/history`, {}),
  historyPlan: (name: string, ask: HistoryAsk) => request<HistoryPlan>("POST", `/api/providers/${encodeURIComponent(name)}/history`, ask),
  /** One batch, with the person's press as the human confirmation and, for a conditional save, their confirmation of the conditions shown. */
  historyFetch: (name: string, ask: HistoryAsk, termsConfirmed: boolean) =>
    request<HistoryBatch>("POST", `/api/providers/${encodeURIComponent(name)}/history`, { ...ask, fetch: true, human_confirmed: true, ...(termsConfirmed ? { terms_confirmed: true } : {}) }),
  doctor: (name: string) => request<ProviderDoctor>("POST", `/api/providers/${encodeURIComponent(name)}/doctor`, {}),
  /** Reads the accounts the provider can see. Only after the person confirmed; nothing is stored. */
  accounts: (name: string) => request<ProviderAccounts>("POST", `/api/providers/${encodeURIComponent(name)}/accounts`, { human_confirmed: true }),
  /** Reads the balance and the positions of one account and currency. Only after the person confirmed; nothing is stored. */
  read: (name: string, account: string | undefined, currency: string) =>
    request<ProviderRead>("POST", `/api/providers/${encodeURIComponent(name)}/read`, { human_confirmed: true, ...(account ? { account } : {}), currency }),
};

export type ProviderEnv = "REAL" | "PAPER" | "SIMULATED" | "UNKNOWN";
export type ProviderAccount = {
  account: string;
  label?: string;
  env?: ProviderEnv;
  currencies?: string[];
  base_currency?: string;
  /** false: the provider reads the logged-in account but cannot give its number. */
  identified?: boolean;
};
export type ProviderAccounts = { supported: boolean; accounts: ProviderAccount[]; as_of: string };
/** Fields the provider does not return are left out; `unavailable` says why (a reason code per field). */
export type ProviderBalance = { cash?: string; buying_power?: string; net_liquidation?: string; unavailable?: Record<string, string> };
export type ProviderPosition = {
  instrument: { market?: string; symbol?: string } | string;
  quantity?: string;
  avg_price?: string;
  market_value?: string;
  currency?: string;
};
export type ProviderRead = {
  currency?: string;
  balance?: ProviderBalance;
  positions: ProviderPosition[];
  /** Why the positions could not be given (a reason code, or a code per field). */
  positions_unavailable?: string | Record<string, string>;
  as_of?: string;
  positions_as_of?: string;
  method?: string;
};

/** The newest evening report as kept (`reports/<day>.json`, trading.md §8.1): its text, and each channel's outcome once it was sent (`{}` before). */
export type KeptReport = { day: string; created_at: string; text: string; sent: Record<string, string> };

export const reportApi = {
  latest: () => request<{ report: KeptReport | null }>("GET", "/api/reports/latest"),
};

export const notifyApi = {
  state: () => request<NotifyState>("GET", "/api/notify"),
  saveLine: (line: { channel_access_token: string; to: string }) => request<NotifyState>("PUT", "/api/notify/line", line),
  saveMail: (mail: MailSettings) => request<NotifyState>("PUT", "/api/notify/mail", mail),
  test: (channel: NotifyChannel) => request<{ outcome: string }>("POST", "/api/notify/test", { channel }),
};

// The QQL results (docs/spec/qql.md §5): the latest saved run of a query, drawn by /qql/<id>.

/** The distribution of values over the windows (`{count: 0}` alone when there is none). */
export type Distribution = {
  count: number; mean?: number | null; min?: number | null; p05?: number | null; p25?: number | null; median?: number | null;
  p75?: number | null; p95?: number | null; max?: number | null; positive?: number | null;
};
export type PortfolioRun = {
  initial_cash: string;
  settings: Settings;
  max_positions: number | null;
  /** Per axis of `vary`: this run's label. */
  labels?: Record<string, string | number | boolean>;
  /** Why the data refuses this run: its values are then empty. */
  refused?: { code: string; message: string };
  total_return: Distribution;
  maximum_drawdown: Distribution;
  budget_capw_return: Distribution;
  sells: Distribution;
  trade_win_rate: Distribution;
  beats: { mkt_capw_return: number | null; budget_capw_return: number | null };
  rank_corr_sells_return: number | null;
  sell_reasons?: { reason: string; sells: number; trades: number; trade_win_rate: number | null; mean_trade_return: number | null; trades_per_window: Distribution }[];
  /** Per run: how the windows used their capital. */
  capital_use?: { cash_ratio_mean: Distribution; top_weight_max: Distribution; insufficient_cash_share: Distribution };
  /** The windows with a holding carried without a price row. */
  stale_windows?: number;
};
export type PortfolioRow = {
  from: string;
  to: string;
  part?: "learn" | "test" | null;
  mkt_capw_return: number | null;
  budget_capw_return: number | null;
  runs: {
    total_return: number | null; maximum_drawdown: number | null; final_equity: number | null; fills: number; buys: number; sells: number;
    trades: number; trade_win_rate: number | null; mean_trade_return: number | null; budget_capw_return: number | null; sell_reason_trades?: number[];
  }[];
};
/** The runs of one group of `vary`: the means over them, without values when one is refused. */
export type PortfolioGroup = {
  labels: Record<string, string | number | boolean>;
  runs: number[];
  refused: { run: number; code: string; message: string }[];
  metrics: {
    total_return: Distribution & { median_range?: [number | null, number | null] };
    beats: { mkt_capw_return: number | null; budget_capw_return: number | null };
  } | null;
  diff?: { median_of_differences: number | null; difference_of_medians: number | null; beats_baseline: number | null } | null;
};
export type PortfolioResult = {
  kind: "portfolio";
  windows: number;
  sessions: number;
  runs: PortfolioRun[];
  groups?: PortfolioGroup[];
  benchmarks: { mkt_capw_return: Distribution; budget_capw_return: Distribution };
  rows: PortfolioRow[];
  split?: {
    at: string; learn_windows: number; test_windows: number; across: number;
    runs: { learn: Distribution; test: Distribution }[];
    rank_corr_medians: number | null;
    /** `test_place` is null when the best learner has no evaluation (the part has no window it ran). */
    best_in_learn: { run: number; learn_median: number | null; test_median: number | null; test_place: number | null; runs: number } | null;
  };
  /** With `compare`: per later run, where it first fills differently from the first run in each window. */
  compare?: PortfolioComparison[];
  /** With `deflate`: how much the best run owes to the choice among the runs tried (docs/spec/qql.md §2.7b). */
  deflated?: PortfolioDeflated;
};
export type PortfolioDeflated = {
  days: number;
  windows_used: number;
  windows_skipped: number;
  /** `prior`, `family` and the line counts are the history's part of the count. */
  trials: { this_query: number; prior: number; total: number; family?: string | null; lines_read?: number; lines_unreadable?: number; complete?: boolean; sharpes_from_history?: number };
  /** Per run, in the order of `runs`' tried ones; a run without a Sharpe ratio has nulls. */
  runs: { labels: Record<string, unknown>; sharpe_daily: number | null; sharpe_annual: number | null; skew: number | null; kurtosis: number | null }[];
  /** `sr0_daily` and `dsr` are null when the chance bar cannot be worked out (`sr_variance_source` is "unavailable", or one trial). */
  best: { run: number; labels: Record<string, unknown>; sharpe_daily: number; sharpe_annual: number; psr: number | null; sr0_daily: number | null; dsr: number | null; dsr_unavailable?: string } | null;
  sr_variance_source: "runs" | "runs_and_history" | "unavailable";
  /** How many Sharpe ratios the variance is taken over; with few, the chance bar comes out too small. */
  sr_variance_n?: number;
  /** The windows used (a hash): Sharpe ratios of earlier tries join the variance only over the same sample. */
  sample?: string;
};
/** One side of a window's first difference: its buys and sells on the fill day and the cash on the decision day. */
export type ComparisonSide = { buys: number; sells: number; cash: string | number | null };
export type PortfolioComparison = {
  a: Record<string, unknown>;
  b: Record<string, unknown>;
  parted: number;
  kinds: Record<string, number>;
  /** Per window (in `rows` order), null when both runs fill the same. */
  first: ({
    fill_day: string;
    decision_day: string | null;
    kind: "INSTRUMENTS" | "QUANTITY";
    a: ComparisonSide;
    b: ComparisonSide;
    differences: { instrument_id: string; a: { quantity: number | null; outcome: string | null }; b: { quantity: number | null; outcome: string | null } }[];
  } | null)[];
};
/** A search's (or template's) table: `tables` of the result. */
export type SearchTable = { name: string; columns: string[]; rows: unknown[][]; total_groups: number | null; truncated: boolean };
export type SavedResult = {
  at: string;
  caller: "screen" | "ai" | "cli";
  query_id: string;
  /** The run's own id (absent in a result saved before runs had ids). */
  run_id?: string;
  query: unknown;
  elapsed_ms: number;
  result_digest: string;
  result: unknown;
  /** The code tag the result was run with now (the page runs the recorded query again; nothing is kept). */
  code?: string;
  /** The last day with daily bars of the data it was run over. */
  data_last_day?: string | null;
  /** The recorded run this was run again from (absent for the run just made). */
  history?: { at: string; caller: string; code: string; elapsed_ms: number; result_digest: string | null };
  /** Whether the result is the recorded run's (the same digest); absent with `history`. */
  same_as_history?: boolean;
  /** portfolio: how many runs have a series (drawn as the `equity:<run>` charts); 0 for a search. */
  series_runs: number;
  /** The result's charts (docs/spec/qql.md §3.1), drawn by the page. */
  charts?: ChartEntry[];
};

export type ChartUnit = "percent" | "count" | "plain";
/** A chart of a saved result's list (`charts`): whole, but a run's chart (its equity bundle and
 *  sells) only by its id, kind and title; all the run's charts are read at once at `run_charts`. */
export type ChartEntry = ({ id: string; kind: ChartDefinition["kind"]; title: string } | ChartDefinition)
  & { data: string; run_charts?: string; image?: string; file?: string };
/** A chart's definition (docs/spec/qql.md §3.1): the same the conversation's images draw. */
export type ChartDefinition = { id: string; title: string; unit: ChartUnit } & (
  | { kind: "bars"; x: string; categories: string[]; series: { name: string; values: (number | null)[] }[] }
  | { kind: "dist"; windows: { part: string; at: string }[];
      rows: { label: string; bench?: boolean; p05: number | null; p25: number | null; median: number | null; p75: number | null; p95: number | null;
        values: (number | null)[] }[] }
  | { kind: "band"; sessions: number; windows: number; at: number[];
      band: { median: (number | null)[]; p05: (number | null)[]; p95: (number | null)[] };
      curves: { values: (number | null)[]; part: string; at: string | null; total_return: number | null }[] }
  | { kind: "scatter"; x: string; x_unit: ChartUnit; y: string; points: { x: number; y: number; part: string; at: string }[] }
);

export const qqlApi = {
  /** The latest run of a query. */
  result: (id: string) => request<SavedResult>("GET", `/api/qql/results/${encodeURIComponent(id)}`),
  /** One run by its id. */
  run: (id: string) => request<SavedResult>("GET", `/api/qql/runs/${encodeURIComponent(id)}`),
  /** One chart's definition, at the list's `data` (an equity bundle's). */
  runCharts: (url: string) => request<{ charts: ChartDefinition[] }>("GET", url),
  /** Runs a query (`POST /api/qql/run`): the result, with its `run_id`, `query_id`, the query as written down and the run's page. */
  runQuery: (query: unknown) => request<Record<string, unknown> & { run_id: string; query_id: string; query: unknown; run_page: string; code: string; elapsed_ms: number; result_digest: string }>("POST", "/api/qql/run", { query }),
  /**
   * Runs an fx_trial_vary with its rows as they are done (`"stream": true`, NDJSON, qql.md 2.11c): `onLine` is told each line
   * (start, rows, done); a line `error` throws. A query refused is a 4xx JSON as for {@link runQuery}. Returns the `done` result.
   */
  runVaryStream: (query: unknown, onLine: (line: VaryLine) => void, signal?: AbortSignal) => runStream(query, onLine, signal),
  /**
   * Runs an `instruments` with `sample` (or `auto`) with its points as they are done (`"stream": true`, NDJSON, qql.md 2.8
   * 途中経過): `onLine` is told each line (start, stage, point, done); a line `error` throws. Returns the `done` result.
   */
  runInstrumentsStream: (query: unknown, onLine: (line: InstrumentsLine) => void, signal?: AbortSignal) => runStream(query, onLine, signal),
  /** Stops a run streaming (its `job` from the start line): the run's answer is then QQL_CANCELLED, its rows so far already sent (qql.md 2.11c). */
  cancelJob: (job: string | number) => request<unknown>("POST", `/api/qql/jobs/${encodeURIComponent(String(job))}/cancel`, {}),
  /** No more stages for a run with `narrow`: the stage going ends, then the answer (409 QQL_JOB_NOT_STAGED without narrow). */
  finishJob: (job: string | number) => request<unknown>("POST", `/api/qql/jobs/${encodeURIComponent(String(job))}/finish`, {}),
  /** One trading day of an fx_trial run: its bars (one-minute unless a frame is named) and the trades held in it. */
  fxDay: (runId: string, day: string, frame?: string) =>
    request<FxDay>("GET", `/api/qql/runs/${encodeURIComponent(runId)}/fx_day/${day}${frame ? `/${frame}` : ""}`),
};

/** A trade of an fx_trial on its day: times are the starts of the trial's bars (a stop or a take filled somewhere inside the exit's bar). */
export type FxDayTrade = {
  entry_time: string; side: "long" | "short"; entry_price: number; exit_time: string; exit_price: number; reason: string; bars: number;
  return: number; pips: number; stop_price: number | null; take_price: number | null;
};
/** One trading day of an fx_trial run (docs/spec/qql.md 2.11 fx_day). */
export type FxDay = {
  kind: "fx_day"; asset: string; pair: string; frame: string; trial_frame: string; pip_size: number; day: string; from: string; to: string;
  bars: { columns: string[]; rows: unknown[][] }; trades: FxDayTrade[];
  open_position: { entry_time: string; side: "long" | "short"; entry_price: number } | null;
  /** The values of the trial's `let` expressions, by name (empty for a trial without one): `t` is the start of a bar of the trial's frame, the value is known when it closes. */
  lines?: FxDayLine[];
};
/** One `let` of the trial over the day: a condition is 1 or 0, else a number (null where it is not known). */
export type FxDayLine = { name: string; text: string; condition: boolean; frame: string; columns: string[]; rows: [string, number | null][] };

/** One pair of the table as the screen's view reads it (GET /api/fx/pairs; times are UTC milliseconds). */
export type FxPairRow = {
  pair: string; pip_size: number;
  held: { first_day: number; last_day: number; days: number } | null;
  last?: { t: number; bid: number; ask: number } | null;
  previous_close?: { t: number; bid: number; ask: number } | null;
  /** The start of the newest minute made from the live rates after `last` (the bars read join those); null when none. */
  live_to?: number | null;
  /** The made-up pair (runtime.md 1.6.2, `XTS_JPY`): invented prices beside the real pairs, shown under `shown_as` (DIG/JPY). */
  synthetic?: boolean; shown_as?: string;
};
/** The bars of one pair over a span, as columns (GET /api/fx/bars): BID and ASK as [open, high, low, close]. */
export type FxBarColumns = {
  pair: string; frame: string; pip_size: number; t: number[]; bid: number[][]; ask: number[][];
  /** How many minutes each bar is made of (not in the bars of seconds). */
  minutes?: number[];
  total: number; truncated: boolean; elapsed_ms: number;
  /** A crypto symbol's bars (GET /api/crypto/bars): traded prices put in both BID and ASK (no spread), and each bar's volume. */
  volume?: number[]; untraded?: boolean[];
  /** The bars of seconds (GET /api/{fx,crypto}/ticks/bars): how many lines each is made of, and the start of the span read when it was cut. */
  ticks?: number[]; from?: number;
  /** A currency pair's bars of seconds: where no rate came for more than about 15 s while the market was open ([from, to], UTC ms). */
  gaps?: [number, number][];
};
/** The ticks of a pair or symbol this machine wrote down (GET /api/{fx,crypto}/ticks/held; UTC ms): what its bars of seconds can be made of. */
export type TicksHeld = { pair: string; held: { first: number; last: number; days: number } | null; widths: number[] };
/** One crypto symbol as GET /api/crypto/symbols answers it (qql.md 2.9a, UTC ms; the currency pairs' row): the minutes taken in. */
export type CryptoSymbolRow = {
  pair: string; pip_size: number;
  held: { first: number; last: number; minutes: number; first_day: number; last_day: number } | null;
  last?: { t: number; bid: number; ask: number } | null;
  previous_close?: { t: number; bid: number; ask: number } | null;
  live_to?: null;
  /** The taking in of the minute bars as it stands for this symbol (qql.md 2.9a; read from a LAN device too): absent before it, null where the Service has no such setting. */
  follow?: { on: boolean; provider: string | null; every: number | null; last: FxFollowLast | null } | null;
};
/** When the market is expected to be shut: from `first`, every `every_ms`, for `length_ms` (the weekly maintenance; expected, not known). */
export type CryptoClosedWindow = { first: number; every_ms: number; length_ms: number; expected: boolean };
export type CryptoSymbols = { pairs: CryptoSymbolRow[]; max_bars: number; closed_windows: CryptoClosedWindow[]; elapsed_ms: number };
/** `GET /api/health`: the build and whether the data can be read; `shut`, the features this build keeps shut (runtime.md 1.11), absent before it. */
export const healthApi = {
  get: () => request<{ build_id?: string; data_root_readable?: boolean; shut?: unknown }>("GET", "/api/health"),
};

/** The crypto symbols' screen (/crypto, the user 2026-12-13: 為替の横に別の入口): read at this machine only, kept in no history. */
export const cryptoApi = {
  symbols: (signal?: AbortSignal) => request<CryptoSymbols>("GET", "/api/crypto/symbols", undefined, signal),
  bars: (symbol: string, frame: string, from: number, to: number, signal?: AbortSignal) =>
    request<FxBarColumns>("GET", `/api/crypto/bars/${symbol}/${frame}/${Math.floor(from)}/${Math.ceil(to)}`, undefined, signal),
  /** The trades written down. */
  ticksHeld: (symbol: string, signal?: AbortSignal) => request<TicksHeld>("GET", `/api/crypto/ticks/held/${symbol}`, undefined, signal),
  /** Bars of `seconds` made from the trades written down: not the venue's bars. */
  secondBars: (symbol: string, seconds: number, from: number, to: number, signal?: AbortSignal) =>
    request<FxBarColumns>("GET", `/api/crypto/ticks/bars/${symbol}/${seconds}/${Math.floor(from)}/${Math.ceil(to)}`, undefined, signal),
  /** The minutes made of the trades written down after the last minute bar held, as the currency pairs' live minutes (not the venue's bars); with `before` (UTC ms), of the trades before it only. */
  live: (symbol: string, before?: number, signal?: AbortSignal) =>
    request<FxLive>("GET", `/api/crypto/live/${symbol}${before === undefined ? "" : `/${Math.floor(before)}`}`, undefined, signal),
  /** The trades written down after `next` of the read before (none: the end of the newest file), the newest 200 at most; none while the symbol is not written down. This machine's screen only. */
  recent: (symbol: string, next: CryptoRecentPlace | null, signal?: AbortSignal) =>
    request<CryptoRecent>("GET", `/api/crypto/ticks/recent/${symbol}${next ? `/${next.day}/${next.at}` : ""}`, undefined, signal),
};
/** One trade written down: its time (UTC ms), the taker's side, the price and the size. */
export type CryptoTrade = [number, "BUY" | "SELL", number, number];
/** A Strategy bound to a crypto symbol (qql.md 2.9i): the currency pairs' row without the orders' marks, with the assumed spread and carry it is judged with. */
export type CryptoWatchRow = Omit<FxWatchRow, "auto" | "has_stop_loss" | "has_take_profit"> & { spread_bps: number; carry_bps_per_day: number };
export type CryptoWatched = { pairs: Record<string, { bindings: CryptoWatchRow[] }> };
/** The signals of crypto symbols (qql.md 2.9i): judged and written down, nothing ordered. This machine's own screen only. */
export const cryptoWatchApi = {
  watch: (signal?: AbortSignal) => request<CryptoWatched>("GET", "/api/crypto/watch", undefined, signal),
  /** Binds that version of the Strategy `id` to the symbol with its assumed spread and carry, turns its signals on or off, or (`version: null`) unbinds it. */
  bind: (symbol: string, id: string, body: { version: number | null; signal: boolean; spread_bps: number; carry_bps_per_day: number }) =>
    request<CryptoWatched>("PUT", `/api/crypto/watch/${symbol}/${id}`, { human_confirmed: true, ...body }),
};
/** Where a read of the latest trades ended: a day file and the byte after its last whole line. */
export type CryptoRecentPlace = { day: string; at: number };
export type CryptoRecent = { pair: string; writing: boolean; trades: CryptoTrade[]; next: CryptoRecentPlace | null; cut: boolean; elapsed_ms: number };
/** The screen's view of the currency pairs (design 2026-11-25-minute-view): read at this machine only, kept in no history. */
/** One call written down by the Service for a pair whose signals are on (UTC ms; nothing is ordered). */
export type FxCall = {
  strategy: { id: string; version: number }; entry: boolean; side: "long" | "short";
  decided: number; filled: number | null; price: number | null; reason: string | null; recorded: number;
};
/** One Strategy bound to a pair and its signals. */
export type FxWatchRow = {
  strategy: { id: string; version: number }; signal: boolean; since: number | null; changed: number;
  checked: number | null; last_bar: number | null; error: { code: string; message: string } | null;
  calls: FxCall[]; total_calls: number;
  /** The mark of a binding whose calls are ordered for (live.md §6); null or absent: its calls are only written down. */
  auto?: FxAuto | null;
  /** Whether the rule leaves a stop (a take) with the broker on every side it trades; null when the rule cannot be read. */
  has_stop_loss?: boolean | null; has_take_profit?: boolean | null;
};
/** The mark of a binding that orders: the QRP account, the size of each entry, how far its limit crosses the rate (pips), and what an entry waits for when set. */
export type FxAuto = {
  account: string; size: string; cross_pips: string; spread_pips_most?: string; rate_age_ms_most?: number;
  enter_within_s?: number; origin?: string; marked_at: number;
  /** The guard stop (pips from the limit sent) on the entries of a rule without a stop; null or absent: none. */
  guard_stop_pips?: string | null;
};
/**
 * One row of `standing` in `GET /api/fx/auto`: an entry that is sent and waited for (ENTERING), a position held (HELD), or an entry whose result is
 * not known (UNSETTLED). `held_unlisted` and `checked_at` are given for UNSETTLED rows by a Service that has them (absent from an older one):
 * true = the broker holds a position of the same pair and side that may be this entry's fill and is in no line of the ledger; false = none was found;
 * null = not read yet, or the positions could not be read. `checked_at` is the last check (UTC ms; null while `held_unlisted` is null).
 * `positions_unread` (a Service that has the field) is true when the last look could not read the positions (then `held_unlisted` and `checked_at` are null),
 * and `unread_since` is the time of the first look that could not (UTC ms; null while they are read). Absent: an older Service, which cannot tell "not read yet" from "cannot read".
 */
/**
 * `exit_unsettled` of a row of `standing` (a Service that has it; absent from an older one; null when there is no such fact): a close of the automatic
 * entry whose result is not known (`CLOSE_UNKNOWN`: all of it, `PART_UNKNOWN`: a part), or one the Service did not send because the rule's size is larger than
 * the position (`OVER_SIZE`, with `wanted` and `held` as numbers in text). `since` is when the close was sent (UTC ms). `stop` is the state of the stop on the position
 * (`UNKNOWN`: whether one is there is not known). `stop_not_put`: why the stop taken off for a close that is not known was not put again (null: it was, or not looked at yet).
 * `STOP_LEFT`: the position is gone (the row's `stands` is `OVER`) and the stop put while the close was not known may be left at the broker. `STOP_SHORT`: a part
 * turned out not to be closed, and the stop put for what it should leave covers less than the position. Nothing is cancelled or put for either.
 */
export type FxExitUnsettled = {
  kind: "CLOSE_UNKNOWN" | "PART_UNKNOWN" | "OVER_SIZE" | "STOP_LEFT" | "STOP_SHORT"; since?: number;
  stop: "RESTING" | "MISSING" | "NOT_PLACEABLE" | "NONE" | "UNVERIFIED" | "UNKNOWN"; wanted?: string; held?: string;
  stop_not_put?: string | null; stop_size?: string | null; position_size?: string | null; position?: string | null;
};
export type FxStanding = {
  plan_id: string; pair: string; strategy: { id: string; version: number }; decided?: number;
  stands: "ENTERING" | "HELD" | "UNSETTLED" | "OVER"; held_unlisted?: boolean | null; checked_at?: number | null; positions_unread?: boolean; unread_since?: number | null;
  step?: { state?: string; sent_at?: number; side?: string } | null;
  exit_unsettled?: FxExitUnsettled | null;
};
/** `GET /api/fx/auto?account=`: what the signals' orders of the account stand at (the day's signals, plans and reasons are not used by the screen). */
export type FxAutoBook = {
  account: string; standing: FxStanding[];
  /** The day's (UTC) signals and the signals the automatic orders passed over, with the reason (`at`: when it was written, UTC ms). Absent from an older Service. */
  day?: string;
  signals?: { id: string; pair: string; strategy: { id: string; version: number }; side: "BUY" | "SELL"; decided: number }[];
  skips?: { id: string; reason: string; at: number }[];
};
/** `GET /api/fx/watch`: the Strategies bound to each pair (4 at most, in the order bound), each judged and written down apart. */
export type FxWatched = { pairs: Record<string, { bindings: FxWatchRow[] }> };

/** Pips measured, the side the position pays for counted plus (null with none). */
export type FxSlipStats = { count: number; mean_pips: number | null; max_pips: number | null; min_pips: number | null };
/** `GET /api/fx/slippage`: `signals` (the rate when a call was written against the fill the trial assumes; not an order's slip) and `orders` (manual market entries). */
export type FxSlippage = {
  pair: string | null; from: number; to: number;
  signals: FxSlipStats & { hours: (FxSlipStats & { hour: number })[] };
  orders: FxSlipStats & { hours: (FxSlipStats & { hour: number })[] };
  days_read: number; lines_unreadable: number; notes: string[];
};
/** A pair's latest quote: BID and ASK and the rate's time (UTC ms). */
export type FxQuote = { pair: string; bid: number; ask: number; t: number; /** The made-up pair's (no closing hours). */ synthetic?: boolean };
/** One minute made by the Service from the live rates (UTC ms): BID and ASK as [open, high, low, close], the count of rates, and whether rates may be missing. */
export type FxLiveBar = { t: number; bid: [number, number, number, number]; ask: [number, number, number, number]; ticks: number; first: number; last: number; gap: boolean };
/** `GET /api/fx/live/<pair>`: the minute being made, the newest finished minutes (up to 240) and the last rate; empty without a live provider. */
export type FxLive = { pair: string; provider: string | null; current: FxLiveBar | null; bars: FxLiveBar[]; last: { bid: number; ask: number; t: number; received: number } | null; as_of?: number };

/** The last run of the taking in of one pair (`GET /api/fx/follow`): its state and counts, no prices; null before the first. */
/** A pair's last round (or, while one is taking it in, its progress: `going`, and `through` the time it reached). */
export type FxFollowLast = { status: string | number; code?: string | null; rows?: number | null; view?: string | number | null; batches?: number | null; done?: number | string | boolean | null; elapsed_ms?: number | null; going?: boolean; through?: string | null };
/** The taking in of the official FX bars (docs/spec/qql.md 2.9d): on or off, every how many minutes, which pairs from which provider. */
export type FxFollow = { on: boolean; every: number; pairs: { provider: string; pair: string; last: FxFollowLast | null }[]; every_choices: number[]; pair_choices: string[] };

/** `GET /api/fx/ticks/capture` (qql.md 2.9f): the rates written down, kept about half a year. Times are UTC ms. */
export interface FxTickCapture {
  capturing: boolean; pairs: string[] | null; started: number | null;
  /** Why it ended: FULL (today alone over the most), STOPPED (a person stopped it), WRITE_FAILED, BEHIND; UNTIL from before the rolling year. */
  stopped: string | null; stopped_at: number | null;
  /** The most bytes and the days kept (183 days, about half a year: older days, and the oldest over the most bytes, are deleted day by day). */
  bytes: number; max_bytes: number; max_days: number; max_pairs: number;
  /** The last deleting of the oldest days. */
  pruned: { at: number; files: number; bytes: number } | null;
}
export const fxTicksApi = {
  /** This machine's screen only (403 elsewhere). */
  read: (signal?: AbortSignal) => request<FxTickCapture>("GET", "/api/fx/ticks/capture", undefined, signal),
  /** The person's own press: the pairs, no days (they roll). 409 FX_TICKS_GOING when going. */
  start: (pairs: string[]) => request<FxTickCapture>("PUT", "/api/fx/ticks/capture", { human_confirmed: true, pairs }),
  stop: () => request<FxTickCapture>("PUT", "/api/fx/ticks/capture", { human_confirmed: true, stop: true }),
};

/** `GET /api/crypto/ticks/capture` (qql.md 2.9h): the crypto trades written down, a rolling year. Times are UTC ms. No price. */
export interface CryptoTickCapture extends FxTickCapture {
  /** Since the Service started: trades and the delay from a trade's own time to its arrival, by symbol. */
  since_start: { symbols: Record<string, { trades: number; delay_mean_ms: number | null; delay_max_ms: number; last_received: number | null }>; unreadable: number; epochs_changed: number };
}
export const cryptoTicksApi = {
  /** This machine's screen only (403 elsewhere). */
  read: (signal?: AbortSignal) => request<CryptoTickCapture>("GET", "/api/crypto/ticks/capture", undefined, signal),
  /** The person's own press: all three symbols, no days (a rolling year). 409 CRYPTO_TICKS_GOING when going. */
  start: () => request<CryptoTickCapture>("PUT", "/api/crypto/ticks/capture", { human_confirmed: true }),
  stop: () => request<CryptoTickCapture>("PUT", "/api/crypto/ticks/capture", { human_confirmed: true, stop: true }),
};

export const fxFollowApi = {
  /** This machine's screen only (403 from the home LAN), 404 FX_FOLLOW_UNAVAILABLE when this start does not run it. */
  read: (signal?: AbortSignal) => request<FxFollow>("GET", "/api/fx/follow", undefined, signal),
  /** The person's own button: `human_confirmed` stands for writing the file by hand. No pairs stops the taking in. */
  write: (every: number, pairs: { provider: string; pair: string }[]) =>
    request<FxFollow>("PUT", "/api/fx/follow", { human_confirmed: true, every, pairs }),
};

/** The taking in of the crypto symbols' 1-minute bars (qql.md 2.9i, `crypto-follow`): the currency pairs' form, the symbols as `pair`. */
export const cryptoFollowApi = {
  /** This machine's screen only (403 from the home LAN), 404 CRYPTO_FOLLOW_UNAVAILABLE when this start does not run it. */
  read: (signal?: AbortSignal) => request<FxFollow>("GET", "/api/crypto/follow", undefined, signal),
  write: (every: number, pairs: { provider: string; pair: string }[]) =>
    request<FxFollow>("PUT", "/api/crypto/follow", { human_confirmed: true, every, pairs }),
};

type FxPairs = { pairs: FxPairRow[]; max_bars: number; elapsed_ms: number };
/** How long a read of the pairs serves the 為替 screen's first look (`recentPairs`). */
const PAIRS_SHARED_MS = 5_000;
let pairsRead: { at: number; read: Promise<FxPairs> } | undefined;
/** A new read of the pairs, kept for `recentPairs`. */
function readPairs(signal?: AbortSignal): Promise<FxPairs> {
  const read = request<FxPairs>("GET", "/api/fx/pairs", undefined, signal);
  const kept = { at: Date.now(), read };
  pairsRead = kept;
  read.catch(() => { if (pairsRead === kept) pairsRead = undefined; });
  return read;
}
/**
 * The pairs read in the last 5 s (or being read), else a new read: the 為替 screen's first look takes the read the menu has just made
 * (App, the kinds of data). Measured 2026-12-16 (100 ms added to each round trip): the screen asked the Service five times in a
 * row before its chart, one of them for this same list. A caller's signal stops only its own wait.
 */
function recentPairs(signal?: AbortSignal): Promise<FxPairs> {
  const kept = pairsRead;
  if (!kept || Date.now() - kept.at > PAIRS_SHARED_MS) return readPairs(signal);
  if (!signal) return kept.read;
  return new Promise((resolve, reject) => {
    const stop = () => reject(new DOMException("aborted", "AbortError"));
    if (signal.aborted) { stop(); return; }
    signal.addEventListener("abort", stop, { once: true });
    kept.read.then(r => { signal.removeEventListener("abort", stop); resolve(r); }, e => { signal.removeEventListener("abort", stop); reject(e); });
  });
}
/** For tests: the next read of the pairs asks the Service. */
export function forgetPairs() { pairsRead = undefined; }

/** The ledgers of FX orders of one QRP account (GET /api/fx/ledger): `manual` the orders pressed on the screen, `auto` the automatic ones. */
export type FxLedgerState = "OK" | "NEW" | "MISSING" | "UNREADABLE";
export type FxLedgerOf = {
  state: FxLedgerState; since?: number | null; /** The months of the ledger that are gone (MISSING), e.g. ["2026-12"]. */ missing_months?: string[];
  /** UNREADABLE because a line of a month's file is damaged (waiting does not mend it): the file (e.g. "2027-01.ndjson") and the line (1-based; null when it cannot be told). Absent for any other way of being unreadable. */
  damaged?: { month?: string; line?: number | null };
  /** Since when (UTC ms) the Service could not write the ledger (the disk is full, say); absent or null: it can, as far as it knows. The ledger can be read all the same (`state` OK). */
  not_written_since?: number | null;
};
export type FxLedgers = { account: string; ledgers: { manual?: FxLedgerOf; auto?: FxLedgerOf } };
/** What the broker holds when a ledger is made again (a count: the answer's number, or the length of a list it gives). */
export type FxBrokerHolds = { positions: number; orders: number; pairs: string[]; ids: string[]; readyInMs: number | null; /** Filled IFD / IFDOCO whose stop-loss or take-profit leg waits at the broker (not among `orders`, and not sent back with the accepted counts). Absent from an older Service. */ guards?: number };
/** The answer of a restart: made again (with what the broker showed), or not yet (the broker holds something and the person has not said it is known; a just-sent order is waited for). */
export type FxLedgerRestartAnswer =
  | { kind: "restarted"; missingMonths: string[]; broker: FxBrokerHolds | null }
  | { kind: "holds" | "wait"; broker: FxBrokerHolds };
const countOf = (v: unknown) => Array.isArray(v) ? v.length : typeof v === "number" ? v : 0;
function brokerOf(v: unknown): FxBrokerHolds | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  return { positions: countOf(o.positions), orders: countOf(o.orders), pairs: Array.isArray(o.pairs) ? o.pairs.filter((p): p is string => typeof p === "string") : [], ids: Array.isArray(o.ids) ? o.ids.filter(i => typeof i === "string" || typeof i === "number").map(String) : [], readyInMs: typeof o.ready_in_ms === "number" ? o.ready_in_ms : null, ...(typeof o.guards === "number" ? { guards: o.guards } : {}) };
}
/** What the broker holds that the ledgers do not explain (`POST /api/fx/ledger/checked`, 409 FX_LEDGER_BROKER_HOLDS): the counts, and the ids beside them. `complete` false: the fills of the last day were not all read. */
export type FxUnexplained = { positions: number; orders: number; executions: number; ids: { positions: string[]; orders: string[]; executions: string[] }; complete: boolean | null };
/** The answer of "checked": accepted (until the Service is stopped), or the broker holds something the ledgers do not explain and the person has not said it is known. */
export type FxLedgerCheckedAnswer = { kind: "checked"; found: { positions: number; orders: number; executions: number } | null } | { kind: "holds"; found: FxUnexplained };
const idList = (v: unknown): string[] => Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
const heldCount = (v: unknown): number => typeof v === "number" && Number.isFinite(v) ? v : 0;
export const fxLedgerApi = {
  /** MISSING: the ledger was made before and cannot be found (orders and the checks stand still); UNREADABLE: it cannot be read now. `since`: when the checks first found it so (UTC ms), null when they have not looked yet. */
  get: (account: string, signal?: AbortSignal) => request<FxLedgers>("GET", `/api/fx/ledger?account=${encodeURIComponent(account)}`, undefined, signal),
  /**
   * Makes the ledger again and lets the orders and the checks go on; only while it is MISSING (409 FX_LEDGER_NOT_MISSING otherwise). The Service reads what the broker
   * holds first: 409 FX_LEDGER_BROKER_HOLDS (positions or unfilled orders remain: sent again with `accept` (what was shown: positions, orders, pairs, ids) once the person has said it is known; if what the broker holds differs by then the Service answers HOLDS again with the present values), 409 FX_LEDGER_RESTART_WAIT
   * (a just-sent order is waited for: pressed again after `readyInMs`), 503 FX_LEDGER_BROKER_UNREAD (the broker was not read: nothing was done). This machine's screen only.
   */
  async restart(account: string, kind: "manual" | "auto", accept: FxBrokerHolds | null = null): Promise<FxLedgerRestartAnswer> {
    const response = await reach(() => fetch("/api/fx/ledger/restart", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ account, kind, human_confirmed: true, ...(accept ? { accept_open: { positions: accept.positions, orders: accept.orders, pairs: accept.pairs, ...(accept.ids.length > 0 ? { ids: accept.ids } : {}) } } : {}) }) }));
    const value = await response.json().catch(() => null) as Record<string, unknown> | null;
    const error = value?.error as { code?: string; message?: string; details?: unknown } | undefined;
    if (response.ok) return { kind: "restarted", missingMonths: Array.isArray(value?.missing_months) ? (value.missing_months as unknown[]).filter((m): m is string => typeof m === "string") : [], broker: brokerOf(value?.broker) };
    if (response.status === 409 && (error?.code === "FX_LEDGER_BROKER_HOLDS" || error?.code === "FX_LEDGER_RESTART_WAIT")) {
      // The counts are beside the error in the body (positions, orders, pairs, ready_in_ms); `error.details` is read too, should a form carry them there.
      const broker = brokerOf(error.details) ?? brokerOf(value);
      if (broker) return { kind: error.code === "FX_LEDGER_BROKER_HOLDS" ? "holds" : "wait", broker };
    }
    const code = error?.code, message = error?.message ?? UNREACHABLE;
    throw new ApiError(response.status, code ? `${message}（${code}）` : message, code, error?.details);
  },
  /**
   * The person has compared the broker with the ledgers (after a plan stopped with LEDGER_BEHIND): the new orders of the account are sent from now on, until the Service is stopped or started again (nothing
   * is saved). Where the broker holds what the ledgers do not explain the first press answers 409 FX_LEDGER_BROKER_HOLDS (counts and ids beside the error); sent again with the same counts and ids (all of them, as shown, in any order) in `accept` it goes
   * through. This machine's screen only.
   */
  async checked(account: string, accept: Pick<FxUnexplained, "positions" | "orders" | "executions" | "ids"> | null = null): Promise<FxLedgerCheckedAnswer> {
    const response = await reach(() => fetch("/api/fx/ledger/checked", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ account, human_confirmed: true, ...(accept ? { accept_open: { positions: accept.positions, orders: accept.orders, executions: accept.executions, ids: accept.ids } } : {}) }) }));
    const value = await response.json().catch(() => null) as Record<string, unknown> | null;
    const error = value?.error as { code?: string; message?: string; details?: unknown } | undefined;
    if (response.ok) {
      const found = value?.found as Record<string, unknown> | undefined;
      return { kind: "checked", found: found ? { positions: heldCount(found.positions), orders: heldCount(found.orders), executions: heldCount(found.executions) } : null };
    }
    if (response.status === 409 && error?.code === "FX_LEDGER_BROKER_HOLDS" && value) {
      const ids = (value.ids ?? {}) as Record<string, unknown>;
      return { kind: "holds", found: { positions: heldCount(value.positions), orders: heldCount(value.orders), executions: heldCount(value.executions), ids: { positions: idList(ids.positions), orders: idList(ids.orders), executions: idList(ids.executions) }, complete: typeof value.complete === "boolean" ? value.complete : null } };
    }
    const code = error?.code, message = error?.message ?? UNREACHABLE;
    throw new ApiError(response.status, code ? `${message}（${code}）` : message, code, error?.details);
  },
};

export const fxViewApi = {
  watch: (signal?: AbortSignal) => request<FxWatched>("GET", "/api/fx/watch", undefined, signal),
  /** Binds that version of the Strategy `id` to the pair beside the others bound, turns its signals on or off, or (`version: null`) unbinds it. */
  bind: (pair: string, id: string, version: number | null, on: boolean) =>
    request<FxWatched>("PUT", `/api/fx/watch/${pair}/${id}`, { human_confirmed: true, version, signal: on }),
  /** The orders of the signals of one QRP account that stand now (the unsettled entries among them). */
  auto: (account: string, signal?: AbortSignal) => request<FxAutoBook>("GET", `/api/fx/auto?account=${encodeURIComponent(account)}`, undefined, signal),
  /** Marks a binding as one whose calls are ordered for, changes the mark, or (`auto: null`) takes it off. Taken at this machine's own screen only. */
  mark: (pair: string, id: string, auto: Omit<FxAuto, "marked_at"> | null) =>
    request<FxWatched>("PUT", `/api/fx/watch/${pair}/${id}/auto`, { human_confirmed: true, auto }),
  /** One line of the Service log for a read the screen drew (counts and times only). */
  log: (line: { pair: string; frame: string; mode: "auto" | "manual" | "grid"; charts?: number; bars: number; server_ms: number; total_ms: number; draw_ms: number; calc_ms?: number; lines?: number }) =>
    // The public demo keeps no log of the screens (403): not sent there.
    isPublicDemo() ? Promise.resolve({ ok: true }) : request<{ ok: boolean }>("POST", "/api/fx/log", line),
  pairs: readPairs,
  /** The pairs as read in the last 5 s, else read now: for the 為替 screen's first look. */
  recentPairs,
  /** The latest BID and ASK of every pair (the provider's quotes, not kept; the same answer for 1.5 s). 404 FX_QUOTES_UNAVAILABLE without a provider. While the market is closed: 200 with closed: true, opens_at (UTC ms) and the last rates kept (not asked of the provider). */
  live: (pair: string, signal?: AbortSignal) => request<FxLive>("GET", `/api/fx/live/${pair}`, undefined, signal),
  ticker: (signal?: AbortSignal) => request<{ pairs: FxQuote[]; elapsed_ms: number; provider?: string; as_of?: number; cached: boolean; closed?: true; opens_at?: number; source?: string }>("GET", "/api/fx/ticker", undefined, signal),
  /** The shapes the chart draws (`GET /api/fx/shapes/…`, the answer of QQL `fx_shapes` with the live minutes joined; not in the QQL history). */
  shapes: (path: string, signal?: AbortSignal) => request<Record<string, unknown>>("GET", path, undefined, signal),
  bars: (pair: string, frame: string, from: number, to: number, signal?: AbortSignal) =>
    request<FxBarColumns>("GET", `/api/fx/bars/${pair}/${frame}/${Math.floor(from)}/${Math.ceil(to)}`, undefined, signal),
  /** The rates written down (qql.md 2.9f): their first and last time. */
  ticksHeld: (pair: string, signal?: AbortSignal) => request<TicksHeld>("GET", `/api/fx/ticks/held/${pair}`, undefined, signal),
  /** Bars of `seconds` made from the rates written down: not the venue's bars, with the gaps where no rate came. */
  secondBars: (pair: string, seconds: number, from: number, to: number, signal?: AbortSignal) =>
    request<FxBarColumns>("GET", `/api/fx/ticks/bars/${pair}/${seconds}/${Math.floor(from)}/${Math.ceil(to)}`, undefined, signal),
  /** The slips measured over a period (qql.md 2.9b, UTC ms, at most 92 days): the calls written down and the manual market entries, apart. */
  slippage: (pair: string, from: number, to: number, signal?: AbortSignal) =>
    request<FxSlippage>("GET", `/api/fx/slippage/${pair}/${Math.floor(from)}/${Math.ceil(to)}`, undefined, signal),
};

// 為替の手動の注文: this machine's screen only; amounts, prices and sizes
// are decimal strings, times UTC ms.

export type FxOrderAction = "open" | "add" | "close" | "protect" | "cancel";
export type FxOrderAsk = {
  account: string; pair: string; action: FxOrderAction;
  side?: "BUY" | "SELL" | null; size?: string | null; bound_pips?: string | null;
  stop_pips?: string | null; take_pips?: string | null; stop_price?: string | null; take_price?: string | null;
  position?: string | null; order_type?: "MARKET" | "LIMIT" | null; price?: string | null; client_ids?: string[] | null;
  /** How a new position goes in: at the market, or a limit with its stop (and take) in one order (IFD・IFDOCO; `limit_pips` from the rate now, the favourable way). */
  entry?: "MARKET" | "IFDOCO" | null; limit_pips?: string | null;
};
export type FxOrderStepPlan = {
  n: number; kind: "MARKET" | "LIMIT" | "STOP" | "OCO" | "CANCEL" | string; position_effect?: "OPEN" | "CLOSE"; side?: "BUY" | "SELL";
  size?: string; bound?: string; when: "NOW" | "AFTER_FILL"; of?: number; text: string;
};
export type FxOrderCheck = { name: string; ok: boolean; message?: string; warning?: string; limit?: string; used?: number; effective?: string };
export type FxOrderPlan = {
  plan_id: string; expires_at: number; quote: { bid: string; ask: string; t: number };
  steps: FxOrderStepPlan[]; checks: FxOrderCheck[];
  estimates: { margin_jpy?: string | null; margin_after_ratio?: string; stop_loss_jpy?: string | null; leverage_after?: string | null; worth_after_jpy?: string | null };
  dry_run_only: boolean;
  /** Facts the Service tells with the plan that do not stop it (a close: an order at the broker the record does not know). Absent from an older Service. */
  warnings?: (string | { message: string; words_code?: string | null; words_values?: unknown })[];
};
export type FxOrderStepState = "PLANNED" | "SENT" | "PENDING" | "PARTIALLY_FILLED" | "FILLED" | "CANCELLED" | "REJECTED" | "EXPIRED" | "UNKNOWN" | "SKIPPED";
export type FxOrderStep = {
  n: number; text?: string; client_id?: string; kind: string; position_effect?: "OPEN" | "CLOSE"; side?: "BUY" | "SELL"; size?: string;
  state: FxOrderStepState; filled?: string; avg_price?: string; stop_price?: string; take_price?: string; price?: string;
  position?: string; reason?: string | null; updated_at?: number; ms?: { press_to_ack?: number; press_to_fill?: number }; slip_pips?: string;
  /** A limit to enter not filled in the seconds watched: left resting at the broker (cancel it from the screen). */
  left_resting?: boolean;
};
export type FxOrderRun = {
  plan_id: string; at: number; pair: string; action: FxOrderAction; state: "RUNNING" | "DONE" | "STOPPED";
  stopped: { code: string; message: string } | null; steps: FxOrderStep[];
  /** Words the Service adds to a plan that is over without being stopped: its close was refused after the stop and take-profit were taken off (state stays DONE). Absent or null: nothing to say. */
  notice?: string | null;
  /** The plan stopped or ended with something nobody has looked at (an order of no known result, a filled one whose stop was not put on, a close refused after the stop was taken off): new orders an AI sends for its pair are refused (`FX_AI_HELD`) until the person says they have looked (`checked`). Absent: it holds nothing. */
  holds_ai?: boolean;
  /** A mark the Service puts on a plan whose words hold a sentence the screen says in its own language: LEDGER_UNREAD = the ledger of orders could not be read (so it is not known whether the other stop-loss and take-profit orders are still on the position). Absent or null: no mark. */
  words_code?: string | null;
  /** The values in the sentence of `words_code` (a count, `{ count: 2 }`). */
  words_values?: unknown;
  /** Who sent it when not the person: `webmcp:<name>`, an AI in the browser by a tool of the screen. */
  by?: string;
};
/** Who made an order: the person's press in QuantsDig, the calls of a Strategy marked 自動 (live.md §6), or something outside QuantsDig. */
export type FxOrigin = "qrp" | "auto" | "outside";
export type FxFill = {
  fill_id: string; at: number; pair: string; side: "BUY" | "SELL"; position_effect: "OPEN" | "CLOSE"; size: string; price: string;
  fee: string; realized_pnl: string | null; position?: string; plan_id?: string | null; origin: FxOrigin;
  /** The Strategy whose calls made the order, for `origin: "auto"`; null otherwise. */
  strategy?: { id: string; version: number } | null;
  /** The id of the order that filled (a step's `client_id` when it is QRP's). */
  client_id?: string | null;
};
export type FxOrders = {
  plans: FxOrderRun[];
  outside: { client_id: string | null; broker_order_id: string; kind: string; side: "BUY" | "SELL"; size: string; state: string; updated_at: number; origin?: FxOrigin; strategy?: { id: string; version: number } | null }[];
  fills: FxFill[]; as_of: number;
  /** What the broker's fills were read as: absent or null = all of them; NOT_READ = the call failed; CUT_OFF = the list may end before its end. `fills` then holds what the record has of them. */
  fills_unread?: "NOT_READ" | "CUT_OFF" | null;
  /** NOT_READ = the broker's list of orders could not be read, and `outside` is empty for that, not because there is none. Absent or null: read. */
  outside_unread?: "NOT_READ" | null;
};
/** What `fxOrdersApi.plans` answers: nothing of the fills or of the orders made outside (they were not read). */
export type FxPlansRead = { plans: FxOrderRun[]; ledger_only?: true; as_of: number };
export type FxPosition = {
  position: string; pair: string; side: "BUY" | "SELL"; size: string; avg_price: string; opened_at: number;
  unrealized_pnl: string; unrealized_pips: string;
  protect: { stop_price: string | null; take_price: string | null; size: string; client_ids: string[]; covered: boolean; stop_distance_pips?: string | null; spread_warning?: string | null } | null;
  origin: FxOrigin;
  /** The Service's own answer to "is it known whether the position has a stop-loss": false only for a position that is not in QuantsDig's record (origin outside) whose record does not cover it; absent from an older Service. */
  stop_known?: boolean;
  /** For a position whose stop-loss is not known: how many orders waiting at the broker (whatever day) may be closing orders of it, none of them in QuantsDig's record. Other positions' orders can be among them. 0 = read and none; null or absent = not read, or the stop-loss is known. */
  closing_orders_at_broker?: number | null;
  /** The Strategy whose calls entered it, for `origin: "auto"`; null otherwise. */
  strategy?: { id: string; version: number } | null;
  /** Said when the stop is nearer than the spread at New York's close is wide (design §8.2); null otherwise. */
  warning?: string | null;
  /** How wide the spread was in the window it widens in (the last 10 days of history; from/to H:MM JST), or null when not measured. */
  wide_spread?: { pips: string; from: string; to: string; days: number } | null;
};
export type FxPositions = {
  positions: FxPosition[];
  balance: { cash: string; available: string; margin: string | null; margin_ratio: string | null; net_liquidation?: string | null };
  /** hedging: the account's own setting, whether it holds a buy and a sell of one pair at once (QRP's rule is no, set per account). */
  limits: { /** The unit a size moves in (the connection's smallest order); absent when the Service does not say. */ size_unit?: string | null; hedging?: boolean; ai_trading?: boolean; new_orders_open?: boolean; daily_count?: { used: number; limit: number }; daily_loss_jpy?: { used: string; limit: string } };
  as_of: number;
};

/** Like `request`, but a refusal keeps its whole answer (a refused plan's `checks` sit beside the error) in `details`. */
async function orderRequest<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const response = await reach(() => fetch(path, body === undefined
    ? { method, signal }
    : { method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body), signal }));
  const value = await response.json().catch(() => null) as { error?: { code?: string; message?: string } } | null;
  if (!response.ok) {
    const code = value?.error?.code;
    const message = value?.error?.message ?? UNREACHABLE;
    throw new ApiError(response.status, code ? `${message}（${code}）` : message, code, value);
  }
  return value as T;
}

export const fxOrdersApi = {
  /** The order's plan (nothing is sent): its steps in words, the checks and the estimates, valid for a short while. */
  plan: (ask: FxOrderAsk, signal?: AbortSignal) => orderRequest<FxOrderPlan>("POST", "/api/fx/orders", { dry_run: true, ...ask }, signal),
  /** The same for a tool of the screen (`by: "webmcp:<name>"`): a new order the Service holds back from an AI is refused here already (`FX_AI_HELD`). */
  planBy: (ask: FxOrderAsk, by: string) => orderRequest<FxOrderPlan>("POST", "/api/fx/orders", { dry_run: true, ...ask, by }),
  /** The person has looked at the broker's screen for one stopped plan (`holds_ai`): it holds an AI's new orders no more, until the Service is stopped (nothing is saved, nothing is sent to the broker). */
  checked: (account: string, planId: string) => orderRequest<unknown>("POST", "/api/fx/orders/checked", { account, plan_id: planId, human_confirmed: true }),
  /** Sends a plan as it was shown, on the person's own press (nothing about the order is made again here). */
  send: (planId: string, pressedAt: number) => orderRequest<FxOrderRun>("POST", "/api/fx/orders", { plan_id: planId, human_confirmed: true, pressed_at: pressedAt }),
  /** Sends a plan by a tool of the screen in the press's place (`by: "webmcp:<name>"`, never with the person's confirmation): the Service takes it only for an account that lets AIs send. */
  sendBy: (planId: string, by: string, pressedAt: number) => orderRequest<FxOrderRun>("POST", "/api/fx/orders", { plan_id: planId, by, pressed_at: pressedAt }),
  /** The orders of the last 24 hours, and those not over whenever they were pressed (no `day` is asked for: a stop must not leave the screen at midnight). */
  list: (account: string, signal?: AbortSignal) =>
    orderRequest<FxOrders>("GET", `/api/fx/orders?account=${encodeURIComponent(account)}`, undefined, signal),
  /** The plans of `list` as the Service's own record has them now: the broker is not asked and no order waits for this read, so it can be read again and again. */
  plans: (account: string, signal?: AbortSignal) =>
    orderRequest<FxPlansRead>("GET", `/api/fx/orders?account=${encodeURIComponent(account)}&ledger_only=1`, undefined, signal),
  positions: (account: string, signal?: AbortSignal) =>
    orderRequest<FxPositions>("GET", `/api/fx/positions?account=${encodeURIComponent(account)}`, undefined, signal),
  /** `GET /api/fx/book` (live.md §7): every position of the account in one table, whoever opened it (from the ledgers; reads only). */
  book: (account: string, signal?: AbortSignal) =>
    orderRequest<FxBook>("GET", `/api/fx/book?account=${encodeURIComponent(account)}`, undefined, signal),
};

/** What one speed run measured (`quantsdig bench --json`, bench_fx.rs): synthetic 1-minute bars of one pair and a moving-average cross. */
export type BenchReport = {
  bench: string; build?: string | null; os: string; arch: string; cpu: string | null; threads: number;
  years: number; bars: number; trades: number; digest: string; runs_ms: number[]; best_ms: number;
  bars_per_second: number; floor_ms: number; over_floor: number; generate_ms: number;
  /** The fastest run's time by step (absent from a build before it): they add up to `best_ms`. */
  steps?: BenchStepTime[];
  /** How many variants a multi bench runs at once (`fx-sma-mt-1`; not sent): its `bars` are one variant's, its `bars_per_second` bars × variants. */
  points?: number;
  /** As the run began (not sent). */
  power?: BenchPower;
};
/** One step of a run and its time: read (the bars), eval (the expressions), trade (following the trades), result (making the result). */
export type BenchStepTime = { name: string; ms: number };
/**
 * A run of `fx-tick-1`: the time from a rate handed in to the signal written, in ms (the smaller, the
 * faster), the median of `samples` (the first ones left out). Its `steps` are the median's by step. No `bars_per_second`; never sent.
 */
export type BenchTickReport = {
  bench: string; build?: string | null; os: string; arch: string; cpu: string | null; threads: number;
  years: number; bars: number; frame?: string; frame_bars?: number;
  median_ms: number; p95_ms?: number; best_ms?: number; first_ms?: number; runs_ms?: number[]; bound_ms?: number;
  samples?: number; signals?: number; calls?: number; digest: string; steps?: BenchStepTime[];
  /** As the run began (not sent). */
  power?: BenchPower;
};
/** A step a run tells as it goes (`--progress`): the bars made, then each of the runs. */
export type BenchStep = { step: "bars"; bars: number } | { step: "run"; n: number; of: number; ms: number } | null;
/**
 * What the machine ran on as a run began (bench.rs `power`, 2026-12-20; absent from a build before it): on the charger or on battery,
 * and whether power saving is on (macOS Low Power Mode, Windows battery saver). null where the system does not say.
 */
export type BenchPower = { source: "ac" | "battery" | null; low_power: boolean | null };
/** `power`: now, absent while a run goes (asking would share the machine with the run). */
export type BenchMachine = { os: string; arch: string; cpu: string | null; threads: number; power?: BenchPower };
export type BenchState = {
  /** `bench` is absent from a build before the choice of benches (then it is the single one). */
  running: { years: number; since: number; step: BenchStep; bench?: string } | null;
  last: BenchReport | BenchTickReport | null; error: string | null; ended: number | null;
  machine: BenchMachine; max_years: number;
  /** The benches this build can run (absent: only `fx-sma-1`). */
  benches?: string[];
  /** The years each bench takes (absent: every bench takes 1..max_years). min = max: the period is fixed (2026-12-17, fx-sma-1 is 3 years). */
  bench_years?: Record<string, { min?: number; max: number; default: number }>;
  /** The benches whose run may be sent to the ranking (absent: every bench offered, a build before `fx-tick-1`). */
  sendable?: string[];
  /** The last run that ended well, by bench (in memory: gone when the Service starts again; absent from a build before 2026-12-19). */
  last_by_bench?: Record<string, { ended_at: number; report: BenchReport | BenchTickReport }>;
};

export const benchApi = {
  state: () => request<BenchState>("GET", "/api/bench"),
  /** Starts a run in a process of its own; one at a time (409 BENCH_RUNNING), at this machine's own screen only. */
  start: (years: number, bench?: string) => request<BenchState>("POST", "/api/bench", bench ? { years, bench } : { years }),
  /** The body a send would carry, as it is, and the results sent so far. The first call makes this machine's pseudonymous ID: asked only when the person opens the send. */
  /** `bench` names the bench (2026-12-19, each sent apart); none: fx-sma-1, as before. */
  outgoing: (bench?: string) => request<BenchOutgoing>("GET", bench ? `/api/bench/outgoing?bench=${encodeURIComponent(bench)}` : "/api/bench/outgoing"),
  /** Sends the body shown (`seen` names it to the letter: 409 BENCH_RESULT_CHANGED when what would go is another body, as after a run measured again). */
  send: (digest: string, seen: string, bench?: string) => request<BenchSent>("POST", "/api/bench/send", { ...(bench ? { bench } : {}), digest, seen, human_confirmed: true }),
  withdraw: (id: string) => request<{ withdrawn: string }>("POST", "/api/bench/withdraw", { id, human_confirmed: true }),
  /** Withdraws every result this machine sent and forgets its ID: a later send is another machine. */
  forget: () => request<{ forgotten: boolean; deleted: number }>("POST", "/api/bench/forget", { human_confirmed: true }),
};
export type BenchSentRow = { id: string; problem: string; official: boolean; digest: string; sent_at: string };
export type BenchOutgoing = { body: Record<string, unknown>; seen: string; to: string; sent: BenchSentRow[] };
/** A send: kept (`improved` absent or true), or not better than the one sent before (`improved: false`, nothing changed on the board). */
export type BenchSent = Partial<BenchSentRow> & { id: string; problem: string; official: boolean; improved?: boolean; best_bars_per_second?: number; best_median_ms?: number; best_score?: number };
