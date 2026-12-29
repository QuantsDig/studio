//! Fetching J-Quants V2 and the 日本銀行 USD/JPY rate into the Data Plane (docs/spec/data.md §2).
//!
//! A failure is a fixed error code (`JQUANTS_HTTP_429`, `JQUANTS_CREDENTIAL_MISSING`, the
//! Data Plane's rejection codes, ...). No message carries an API key: HTTP errors are reduced
//! to their status, and transport errors (whose text may hold the request URL) to one code.
//! Only a J-Quants 429 is retried, a bounded number of times after a wait.
//!
//! One `Provider` per source is shared by the Worker, the screen's connection checks and the
//! daily fetch, so the minimum spacing holds across all of their requests.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use qrp_data::{CalendarColumns, DataPlane, Date, Rejection, SourceFields};
use serde_json::{Value, json};
use ureq::Agent;

use crate::queue::{Gap, Narrowed, Progress, RateLimitWait, Source};

const JQUANTS_API: &str = "https://api.jquants.com/v2/";
const BOJ_API: &str = "https://www.stat-search.boj.or.jp/api/v1/";
/// The J-Quants requests per minute when `credentials/jquants-rate-limit` is absent.
pub const JQUANTS_DEFAULT_PER_MINUTE: u32 = 5;
/// How long to wait after a J-Quants 429 before the request is sent again: one rate-limit
/// window.
const JQUANTS_RETRY_WAIT: Duration = Duration::from_secs(60);
/// How many times a request answered 429 is sent again before the fetch fails.
const JQUANTS_RETRIES: u32 = 3;
/// The minimum spacing between two requests to the 日本銀行 API, whose terms ask for no
/// high-frequency access in a short time (no number is given).
const BOJ_INTERVAL: Duration = Duration::from_secs(2);
const JPX_BASE: &str = "https://www.jpx.co.jp/";
/// The spacing of requests to the JPX site (a few pages a day).
const JPX_INTERVAL: Duration = Duration::from_secs(3);
const JPX_USER_AGENT: &str = "Mozilla/5.0 (private research; low frequency)";
const TIMEOUT: Duration = Duration::from_secs(120);
/// A response body larger than this is refused.
const MAX_BODY: u64 = 256 << 20;
/// A J-Quants request that needs more pages than this is refused.
const MAX_PAGES: usize = 10_000;

/// A failure of a fetch, as its error code.
pub type Failure = String;

/// Test-only overrides of the provider base URLs (docs/spec/runtime.md). They are read by the
/// Service at startup and must name a loopback `http://127.0.0.1:<port>/` server, so a key can
/// never be sent to another host through them. They are not a user setting.
pub const TEST_JQUANTS_BASE: &str = "QRP_TEST_JQUANTS_BASE";
pub const TEST_BOJ_BASE: &str = "QRP_TEST_BOJ_BASE";
/// An address nothing listens on, for a provider a test does not use.
#[cfg(test)]
pub const DEAD: &str = "http://127.0.0.1:9/";
pub const TEST_JPX_BASE: &str = "QRP_TEST_JPX_BASE";

/// The HTTP access to one provider, keeping the minimum spacing between its requests.
pub struct Provider {
    /// The prefix of this provider's error codes.
    prefix: &'static str,
    base: String,
    /// Held across the wait and the request, so concurrent users keep the spacing too.
    pace: Mutex<Pace>,
    /// How many requests were sent (each page and each re-send counts).
    sent: AtomicU64,
    /// Of the J-Quants answers received: the rows that hold each field the readers read
    /// ([`Provider::take_fields`]).
    fields: Mutex<SourceFields>,
    /// The wait before re-sending a request answered 429, and how many times; 日本銀行 has none.
    retry_wait: Duration,
    retries: u32,
    /// Where the time of the requests went, per endpoint ([`Provider::take_spent`]).
    spent: Mutex<BTreeMap<String, Spent>>,
    agent: Agent,
}

/// What the requests to one endpoint took since [`Provider::take_spent`] was last called:
/// how many were sent (each page and each re-send counts) and how many of them were
/// answered 429, and the time spent keeping the spacing before a request (`paced`), from
/// sending one to having read its answer (`answering`), and waiting to send one again after
/// a 429 (`waited`). Counts and times only, never what an answer holds.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Spent {
    pub requests: u64,
    pub rate_limited: u64,
    pub paced: Duration,
    pub answering: Duration,
    pub waited: Duration,
}

impl Spent {
    fn add(&mut self, other: &Spent) {
        self.requests += other.requests;
        self.rate_limited += other.rate_limited;
        self.paced += other.paced;
        self.answering += other.answering;
        self.waited += other.waited;
    }
}

/// The most endpoints [`Provider::take_spent`] tells apart; the requests of any further one
/// are counted together under [`SPENT_ELSEWHERE`] (a few hundred bytes in all).
const SPENT_ENDPOINTS: usize = 32;
const SPENT_ELSEWHERE: &str = "(other)";

/// The sum over the endpoints of [`Provider::take_spent`].
pub fn spent_in_all(spent: &BTreeMap<String, Spent>) -> Spent {
    let mut all = Spent::default();
    for one in spent.values() {
        all.add(one);
    }
    all
}

struct Pace {
    interval: Duration,
    last: Instant,
}

/// The spacing that keeps requests within `per_minute`.
fn spacing(per_minute: u32) -> Duration {
    Duration::from_secs(60) / per_minute
}

/// The J-Quants and 日本銀行 providers of a Service.
pub struct Providers {
    pub jquants: Provider,
    pub boj: Provider,
    pub jpx: Provider,
}

impl Providers {
    /// The providers at their public base URLs, or at the test-only loopback overrides when
    /// those are set.
    pub fn from_env() -> Result<Providers, String> {
        let mut providers = Providers {
            jquants: Provider::jquants(),
            boj: Provider::boj(),
            jpx: Provider::jpx(),
        };
        for (name, provider) in [
            (TEST_JQUANTS_BASE, &mut providers.jquants),
            (TEST_BOJ_BASE, &mut providers.boj),
            (TEST_JPX_BASE, &mut providers.jpx),
        ] {
            if let Ok(base) = std::env::var(name) {
                let loopback = base
                    .strip_prefix("http://127.0.0.1:")
                    .and_then(|rest| rest.strip_suffix('/'))
                    .is_some_and(|port| port.parse::<u16>().is_ok());
                if !loopback {
                    return Err(format!(
                        "{name} must be http://127.0.0.1:<port>/ (a test-only override)"
                    ));
                }
                provider.base = base;
            }
        }
        Ok(providers)
    }

    pub fn of(&self, source: Source) -> &Provider {
        match source {
            Source::Jquants => &self.jquants,
            Source::Boj | Source::Fred => &self.boj,
        }
    }
}

impl Provider {
    pub fn jquants() -> Provider {
        let mut provider =
            Provider::new("JQUANTS", JQUANTS_API, spacing(JQUANTS_DEFAULT_PER_MINUTE));
        provider.retry_wait = JQUANTS_RETRY_WAIT;
        provider.retries = JQUANTS_RETRIES;
        provider
    }

    pub fn boj() -> Provider {
        Provider::new("BOJ", BOJ_API, BOJ_INTERVAL)
    }

    /// The JPX site's pages of delistings (docs/spec/data.md §4.11).
    pub fn jpx() -> Provider {
        Provider::new("JPX", JPX_BASE, JPX_INTERVAL)
    }

    /// The body of the JPX page at `path` (relative to the site's root); a status other than
    /// 200 is `JPX_HTTP_<status>`.
    pub fn jpx_page(&self, path: &str) -> Result<Vec<u8>, Failure> {
        self.get(
            path,
            &[],
            Some(("User-Agent", JPX_USER_AGENT)),
            &mut unreported,
        )
    }

    /// A JPX provider at `base` that does not wait, for tests against a local server.
    #[cfg(test)]
    pub fn jpx_at(base: &str) -> Provider {
        let mut provider = Provider::jpx();
        provider.base = base.to_owned();
        provider.set_interval(Duration::ZERO);
        provider
    }

    /// The first request also waits `interval`: a Service starts only after the previous one
    /// has stopped, so this keeps the spacing across Services as well.
    fn new(prefix: &'static str, base: &str, interval: Duration) -> Provider {
        let config = Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .build();
        Provider {
            prefix,
            base: base.to_owned(),
            pace: Mutex::new(Pace {
                interval,
                last: Instant::now(),
            }),
            sent: AtomicU64::new(0),
            fields: Mutex::new(SourceFields::new()),
            retry_wait: Duration::ZERO,
            retries: 0,
            spent: Mutex::new(BTreeMap::new()),
            agent: Agent::new_with_config(config),
        }
    }

    /// A provider of `source` at `base` that does not wait, for tests against a local server.
    #[cfg(test)]
    pub fn at(source: Source, base: &str) -> Provider {
        let mut provider = match source {
            Source::Jquants => Provider::jquants(),
            Source::Boj | Source::Fred => Provider::boj(),
        };
        provider.base = base.to_owned();
        provider.set_interval(Duration::ZERO);
        provider.retry_wait = Duration::ZERO;
        provider
    }

    /// How many requests this provider has sent.
    pub fn sent(&self) -> u64 {
        self.sent.load(Ordering::Relaxed)
    }

    /// Where the time of the requests went since the last call, per endpoint (the path
    /// without its query); the count begins anew.
    pub fn take_spent(&self) -> BTreeMap<String, Spent> {
        std::mem::take(&mut *self.spent.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn spend(&self, endpoint: &str, what: &Spent) {
        let mut spent = self.spent.lock().unwrap_or_else(|e| e.into_inner());
        let endpoint = if spent.contains_key(endpoint) || spent.len() < SPENT_ENDPOINTS {
            endpoint
        } else {
            SPENT_ELSEWHERE
        };
        spent.entry(endpoint.to_owned()).or_default().add(what);
    }

    /// The counts of the J-Quants answers received since the last call, which begins anew.
    pub fn take_fields(&self) -> SourceFields {
        std::mem::take(&mut *self.fields.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn set_interval(&self, interval: Duration) {
        self.pace.lock().unwrap_or_else(|e| e.into_inner()).interval = interval;
    }

    fn failure(&self, what: &str) -> Failure {
        format!("{}_{what}", self.prefix)
    }

    /// `GET <base><endpoint>?<query>` with an optional header; the body of a 200 response.
    /// A 429 is sent again after `retry_wait`, at most `retries` times; `on_wait` is told
    /// before and after each wait.
    fn get(
        &self,
        endpoint: &str,
        query: &[(&str, &str)],
        header: Option<(&str, &str)>,
        on_wait: &mut OnWait<'_>,
    ) -> Result<Vec<u8>, Failure> {
        match self.get_answer(endpoint, query, header, on_wait)? {
            (200, body) => Ok(body),
            (status, _) => Err(self.failure(&format!("HTTP_{status}"))),
        }
    }

    /// Like `get`, but any status other than 429 is returned with its body.
    fn get_answer(
        &self,
        endpoint: &str,
        query: &[(&str, &str)],
        header: Option<(&str, &str)>,
        on_wait: &mut OnWait<'_>,
    ) -> Result<(u16, Vec<u8>), Failure> {
        let mut retry = 0;
        loop {
            match self.get_once(endpoint, query, header) {
                Ok((429, _)) if retry < self.retries => {
                    retry += 1;
                    on_wait(Some(RateLimitWait {
                        retry,
                        retries: self.retries,
                        seconds: self.retry_wait.as_secs(),
                    }))?;
                    thread::sleep(self.retry_wait);
                    self.spend(
                        endpoint,
                        &Spent {
                            waited: self.retry_wait,
                            ..Spent::default()
                        },
                    );
                    on_wait(None)?;
                }
                Ok(answer) => return Ok(answer),
                Err(()) => return Err(self.failure("NETWORK_ERROR")),
            }
        }
    }

    /// One request: its status and body, or `Err` when no response was read.
    fn get_once(
        &self,
        endpoint: &str,
        query: &[(&str, &str)],
        header: Option<(&str, &str)>,
    ) -> Result<(u16, Vec<u8>), ()> {
        let mut pace = self.pace.lock().unwrap_or_else(|e| e.into_inner());
        let paced = pace.interval.saturating_sub(pace.last.elapsed());
        thread::sleep(paced);
        let sending = Instant::now();
        let mut request = self.agent.get(format!("{}{endpoint}", self.base));
        for (name, value) in query {
            request = request.query(*name, *value);
        }
        if let Some((name, value)) = header {
            request = request.header(name, value);
        }
        let result = request.call();
        self.sent.fetch_add(1, Ordering::Relaxed);
        pace.last = Instant::now();
        drop(pace);
        let answer = result.map_err(|_| ()).and_then(|mut response| {
            let status = response.status().as_u16();
            let body = response
                .body_mut()
                .with_config()
                .limit(MAX_BODY)
                .read_to_vec()
                .map_err(|_| ())?;
            Ok((status, body))
        });
        self.spend(
            endpoint,
            &Spent {
                requests: 1,
                rate_limited: u64::from(matches!(answer, Ok((429, _)))),
                paced,
                answering: sending.elapsed(),
                waited: Duration::ZERO,
            },
        );
        answer
    }
}

/// The J-Quants API key: the file `credentials/jquants` in the data root, which must not be
/// readable by group or others. The 日本銀行 API needs no key.
pub fn credential(data_root: &Path) -> Result<String, Failure> {
    use crate::secret_file::Unreadable;
    let path = credential_path(data_root);
    let missing = || "JQUANTS_CREDENTIAL_MISSING".to_owned();
    // A key wrapped on another machine is to be entered again, as a missing one is.
    let key = crate::secret_file::read_text(&path).map_err(|why| match why {
        Unreadable::NotPrivate => "JQUANTS_CREDENTIAL_NOT_PRIVATE".to_owned(),
        Unreadable::Missing | Unreadable::Locked => missing(),
    })?;
    let key = key.trim();
    if key.is_empty() {
        return Err(missing());
    }
    Ok(key.to_owned())
}

/// `credentials/jquants` in the data root.
pub fn credential_path(data_root: &Path) -> std::path::PathBuf {
    data_root.join("credentials").join("jquants")
}

/// `credentials/jquants-rate-limit` in the data root.
pub fn rate_limit_path(data_root: &Path) -> std::path::PathBuf {
    data_root.join("credentials").join("jquants-rate-limit")
}

/// The J-Quants requests per minute of the account's plan: the file
/// `credentials/jquants-rate-limit` (a positive integer), or 5 when it is absent.
pub fn jquants_per_minute(data_root: &Path) -> Result<u32, Failure> {
    let path = rate_limit_path(data_root);
    match fs::read_to_string(&path) {
        Ok(text) => match text.trim().parse::<u32>() {
            Ok(per_minute) if per_minute > 0 => Ok(per_minute),
            _ => Err("JQUANTS_RATE_LIMIT_INVALID".into()),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(JQUANTS_DEFAULT_PER_MINUTE)
        }
        Err(_) => Err("JQUANTS_RATE_LIMIT_INVALID".into()),
    }
}

/// Where a J-Quants fetch leaves, per endpoint, how many of the rows it received hold each
/// field the readers read (docs/spec/data.md §2.3).
pub fn fields_path(data_root: &Path) -> std::path::PathBuf {
    data_root.join("jquants-fields.json")
}

/// Keeps the counts of a fetch through `to` in [`fields_path`] (an endpoint that gave no row
/// keeps what an earlier fetch left) and tells the Service log each read field that none of
/// an endpoint's rows holds. A failure to write is told there too and fails nothing: the
/// file is for a person to look at.
fn record_fields(data_root: &Path, to: Date, fields: &SourceFields) {
    for absent in fields.absent() {
        eprintln!(
            "quantsdig: J-Quants {}: the field {} that is read is in none of the {} rows received",
            absent.endpoint, absent.field, absent.rows
        );
    }
    let path = fields_path(data_root);
    let mut recorded: Value = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(|value: &Value| value["endpoints"].is_object())
        .unwrap_or_else(|| json!({"endpoints": {}}));
    let mut changed = false;
    for (endpoint, counted) in fields.endpoints() {
        if counted.rows > 0 {
            recorded["endpoints"][endpoint] = json!({
                "fetched_to": to,
                "rows": counted.rows,
                "present": counted.present,
            });
            changed = true;
        }
    }
    if !changed {
        return;
    }
    let partial = path.with_extension("json.partial");
    let written =
        fs::write(&partial, recorded.to_string()).and_then(|()| fs::rename(&partial, &path));
    if let Err(error) = written {
        eprintln!("quantsdig: {} not written: {error}", path.display());
    }
}

/// One line for each field this build reads of a J-Quants endpoint that none of the rows of
/// the last fetch with rows of that endpoint held ([`fields_path`]); none without the file.
pub fn absent_fields(data_root: &Path) -> Vec<String> {
    let recorded: Value = fs::read(fields_path(data_root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut lines = Vec::new();
    for endpoint in qrp_data::JQUANTS_ENDPOINTS {
        let entry = &recorded["endpoints"][endpoint];
        let Some(rows) = entry["rows"].as_u64().filter(|rows| *rows > 0) else {
            continue;
        };
        for field in qrp_data::jquants_read_fields(endpoint).unwrap_or_default() {
            if entry["present"][field].as_u64().unwrap_or(0) == 0 {
                lines.push(format!(
                    "J-Quants {endpoint}: the field {field} that is read was in none of the {rows} rows of the fetch through {}",
                    entry["fetched_to"].as_str().unwrap_or("?")
                ));
            }
        }
    }
    lines
}

/// Receives a task's progress after each step and answers whether to go on; `Err` (the screen
/// asked the task to stop) ends the fetch with that code.
pub type Report<'a> = dyn FnMut(Progress, Option<Date>) -> Result<(), Failure> + 'a;

/// Told `Some` before and `None` after each wait for a 429's re-send; `Err` ends the request
/// with that code.
pub type OnWait<'a> = dyn FnMut(Option<RateLimitWait>) -> Result<(), Failure> + 'a;

/// An `OnWait` for requests outside a task (the screen's checks, 日本銀行).
fn unreported(_: Option<RateLimitWait>) -> Result<(), Failure> {
    Ok(())
}

/// Fetches `source` for `from..=to` and publishes it into the Data Plane of `data_root`.
pub fn run(
    data_root: &Path,
    provider: &Provider,
    source: Source,
    from: Date,
    to: Date,
    report: &mut Report<'_>,
) -> Result<(), Failure> {
    let plane = DataPlane::new(data_root);
    match source {
        Source::Jquants => {
            let key = credential(data_root)?;
            provider.set_interval(spacing(jquants_per_minute(data_root)?));
            provider.take_fields();
            let outcome = jquants(&plane, provider, &key, from, to, report);
            record_fields(data_root, to, &provider.take_fields());
            outcome
        }
        Source::Boj => boj(&plane, provider, from, to, report),
        Source::Fred => Err(crate::queue::RETIRED.to_owned()),
    }
}

/// The days the J-Quants subscription covers (旧コード): a daily-bars request for a day before
/// any subscription is answered 400 with the message
/// `Your subscription covers the following dates: <start> ~ <end>`. `end` is the latest day
/// that can be fetched. When the answer is 200 or a 400 without that form (seen after a
/// change from Free to Light, 2026-10-24), the covered days are the first and last day of
/// 7203's daily bars over the whole subscription; the answer is written to the Service log.
pub fn check_jquants(data_root: &Path, provider: &Provider) -> Result<(Date, Date), Failure> {
    let key = credential(data_root)?;
    provider.set_interval(spacing(jquants_per_minute(data_root)?));
    let (status, body) = provider.get_answer(
        "equities/bars/daily",
        &[
            ("code", "72030"),
            ("from", "1900-01-01"),
            ("to", "1900-01-01"),
        ],
        Some(("x-api-key", &key)),
        &mut unreported,
    )?;
    if status != 200 && status != 400 {
        return Err(provider.failure(&format!("HTTP_{status}")));
    }
    let message = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|body| body["message"].as_str().map(str::to_owned));
    if status == 400
        && let Some(range) = message.as_deref().and_then(covered_dates)
    {
        return Ok(range);
    }
    let shown: String = message.unwrap_or_default().chars().take(200).collect();
    eprintln!("quantsdig: J-Quants coverage answer HTTP {status}: {shown:?}; reading 7203's bars");
    let bars = jquants_rows(
        provider,
        &key,
        "equities/bars/daily",
        &[("code", "72030")],
        &mut unreported,
    )?;
    let bars: Value = serde_json::from_slice(&bars).unwrap_or_default();
    let days = bars["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["Date"].as_str().and_then(Date::parse));
    let (first, last) = days.fold(
        (None, None),
        |(first, last): (Option<Date>, Option<Date>), day| {
            (
                Some(first.map_or(day, |f| f.min(day))),
                Some(last.map_or(day, |l| l.max(day))),
            )
        },
    );
    match (first, last) {
        (Some(first), Some(last)) => Ok((first, last)),
        _ => Err("JQUANTS_COVERAGE_NOT_VERIFIED".to_owned()),
    }
}

/// `<start> ~ <end>` of `Your subscription covers the following dates: <start> ~ <end>`.
fn covered_dates(message: &str) -> Option<(Date, Date)> {
    const LEAD: &str = "Your subscription covers the following dates: ";
    let range = &message[message.find(LEAD)? + LEAD.len()..];
    let start = range.get(..10).and_then(Date::parse)?;
    let end = range
        .get(10..13)
        .filter(|sep| *sep == " ~ ")
        .and_then(|_| range.get(13..23))
        .and_then(Date::parse)?;
    (start <= end).then_some((start, end))
}

/// Why `quantsdig upgrade-data-plane` failed: the Data Plane, or a J-Quants request.
#[derive(Debug)]
pub enum UpgradeFailure {
    Data(qrp_data::Error),
    Fetch(Failure),
}

impl From<qrp_data::Error> for UpgradeFailure {
    fn from(error: qrp_data::Error) -> Self {
        UpgradeFailure::Data(error)
    }
}

/// Upgrades the Data Plane of `data_root` to the current format (`DataPlane::upgrade`),
/// with the `equities/master` answer of each day of `classification` (format 2 to 3) and the
/// `fins/summary` and `fins/earnings-date` answers of each calendar day (3 to 4, 4 to 5, 5 to
/// 6); `on_day` is told the number of requests answered so far. A day before the subscription's first day (the window moves forward
/// every day; J-Quants answers it with 400) is not asked, and a `fins/summary` day answered
/// 400 or 403 (outside what the plan serves) counts as unanswered: it holds no disclosure.
pub fn upgrade(
    data_root: &Path,
    provider: &Provider,
    on_day: &mut dyn FnMut(usize),
) -> Result<qrp_data::Upgrade, UpgradeFailure> {
    let plane = DataPlane::new(data_root);
    // A view that only needs the relations added since (format 6 to 7: `fx_bar_m1`, which
    // begins empty) asks no source: no key, no connection.
    if !plane.upgrade_asks_sources().map_err(UpgradeFailure::Data)? {
        let unasked = |_: Date| -> Result<Option<Vec<u8>>, UpgradeFailure> { Ok(None) };
        return plane.upgrade(unasked, unasked, unasked);
    }
    let (first, _) = check_jquants(data_root, provider).map_err(UpgradeFailure::Fetch)?;
    let key = credential(data_root).map_err(UpgradeFailure::Fetch)?;
    let answered = std::cell::Cell::new(0);
    let on_day = std::cell::RefCell::new(on_day);
    let answer = |endpoint: &str, day: Date, skipped: &[u16]| {
        if day < first {
            return Ok(None);
        }
        let date = day.to_string();
        let body = jquants_rows_unless(
            provider,
            &key,
            endpoint,
            &[("date", &date)],
            skipped,
            &mut unreported,
        )
        .map_err(UpgradeFailure::Fetch)?;
        answered.set(answered.get() + 1);
        (on_day.borrow_mut())(answered.get());
        Ok(body.ok())
    };
    plane.upgrade(
        |day| answer("equities/master", day, &[]),
        |day| answer("fins/summary", day, &[400, 403]),
        |day| answer("fins/earnings-date", day, &[400, 403]),
    )
}

/// What [`refetch_fins`] did.
#[derive(Debug, PartialEq, Eq)]
pub struct FinsRefetch {
    /// The calendar days asked (each `fins/summary` and `fins/earnings-date`), and those of
    /// them either request was answered 400 or 403 for.
    pub days: usize,
    pub unanswered: usize,
    pub rebuilt: qrp_data::FinsRebuild,
    /// The view published; `None` when every row built equals the published one.
    pub view: Option<u64>,
}

/// Builds the `fins` rows again from the `fins/summary` and `fins/earnings-date` answers of
/// every calendar day from the later of the subscription's first day and the calendar's
/// first session through its last session, and publishes the rows that differ
/// (`Ingest::rebuild_fins`, docs/spec/data.md §4.10). No other relation is asked or written.
/// The requests are made before the Data Plane's write lock is taken, so a fetch can run
/// meanwhile. A session with a day not answered (400 or 403) between its previous session
/// and itself keeps its published rows. `on_day` is told the number of days asked so far.
pub fn refetch_fins(
    data_root: &Path,
    provider: &Provider,
    on_day: &mut dyn FnMut(usize),
) -> Result<FinsRefetch, UpgradeFailure> {
    let plane = DataPlane::new(data_root);
    let sessions = {
        let view = plane.open_view().map_err(UpgradeFailure::Data)?;
        let mut sessions = Vec::new();
        for chunk in view.calendar(Date(i32::MIN + 1), Date(i32::MAX)).iter() {
            let columns = CalendarColumns::new(chunk);
            for (date, division) in columns.session_dates.iter().zip(columns.division) {
                if matches!(division, 1 | 2) {
                    sessions.push(Date(*date));
                }
            }
        }
        sessions.sort();
        sessions
    };
    let mut answers = qrp_data::FinsAnswers::new();
    let (mut days, mut unanswered) = (0, 0);
    if let (Some(&first_session), Some(&last)) = (sessions.first(), sessions.last()) {
        let (first, _) = check_jquants(data_root, provider).map_err(UpgradeFailure::Fetch)?;
        let key = credential(data_root).map_err(UpgradeFailure::Fetch)?;
        for day in (first.max(first_session).0..=last.0).map(Date) {
            let date = day.to_string();
            let answer = |endpoint: &str| {
                jquants_rows_unless(
                    provider,
                    &key,
                    endpoint,
                    &[("date", &date)],
                    &[400, 403],
                    &mut unreported,
                )
                .map(Result::ok)
                .map_err(UpgradeFailure::Fetch)
            };
            let summary = answer("fins/summary")?;
            let schedule = answer("fins/earnings-date")?;
            days += 1;
            match (summary, schedule) {
                (Some(summary), Some(schedule)) => answers
                    .add(day, &summary, &schedule)
                    .map_err(UpgradeFailure::Data)?,
                _ => unanswered += 1,
            }
            on_day(days);
        }
    }
    let mut ingest = plane.ingest().map_err(UpgradeFailure::Data)?;
    let rebuilt = ingest.rebuild_fins(answers);
    let view = match ingest.publish().map_err(UpgradeFailure::Data)? {
        qrp_data::Publication::Unchanged => None,
        qrp_data::Publication::Published { view, .. } => Some(view),
    };
    Ok(FinsRefetch {
        days,
        unanswered,
        rebuilt,
        view,
    })
}

/// What [`fetch_standard`] did.
#[derive(Debug, PartialEq, Eq)]
pub struct StandardFetch {
    /// The sessions asked.
    pub sessions: usize,
    /// The views published (one per calendar month with a row that differs).
    pub views: usize,
    /// Per request of [`STANDARD_REQUESTS`], in that order.
    pub requests: [StandardRequest; STANDARD_REQUESTS.len()],
}

/// Asks what the Standard plan adds ([`STANDARD_REQUESTS`], docs/spec/data.md §4.17) for
/// every session of the Data Plane's calendar from the later of `from` and the
/// subscription's first day through `to`, and publishes the rows once per calendar month,
/// oldest first: for the days fetched before the plan served them. No other relation is
/// asked or written. The requests of a month are made under the Data Plane's write lock (a
/// fetch waits for the month). Stops asking when the plan serves none of the requests.
/// A run that is cut short is run again: rows already there publish nothing. `on_month` is
/// told the month done and the sessions asked so far.
pub fn fetch_standard(
    data_root: &Path,
    provider: &Provider,
    from: Option<Date>,
    to: Option<Date>,
    on_month: &mut dyn FnMut(&str, usize),
) -> Result<StandardFetch, UpgradeFailure> {
    let plane = DataPlane::new(data_root);
    let sessions = {
        let view = plane.open_view().map_err(UpgradeFailure::Data)?;
        let mut sessions = Vec::new();
        for chunk in view.calendar(Date(i32::MIN + 1), Date(i32::MAX)).iter() {
            let columns = CalendarColumns::new(chunk);
            for (date, division) in columns.session_dates.iter().zip(columns.division) {
                if matches!(division, 1 | 2) {
                    sessions.push(Date(*date));
                }
            }
        }
        sessions.sort();
        sessions
    };
    let mut standard = StandardPlan::default();
    let (mut asked, mut views) = (0, 0);
    if !sessions.is_empty() {
        let (first, _) = check_jquants(data_root, provider).map_err(UpgradeFailure::Fetch)?;
        let key = credential(data_root).map_err(UpgradeFailure::Fetch)?;
        let from = from.map_or(first, |day| day.max(first));
        let to = to.unwrap_or(Date(i32::MAX));
        let wanted: Vec<(Date, String)> = sessions
            .into_iter()
            .filter(|day| (from..=to).contains(day))
            .map(|day| (day, day.to_string()[..7].to_owned()))
            .collect();
        provider.take_fields();
        for month in wanted.chunk_by(|a, b| a.1 == b.1) {
            if standard.requests.iter().all(|request| request.stopped) {
                break;
            }
            let mut ingest = plane.ingest().map_err(UpgradeFailure::Data)?;
            for (session, _) in month {
                standard
                    .step(provider, &key, &mut ingest, *session, &mut unreported)
                    .map_err(UpgradeFailure::Fetch)?;
                asked += 1;
            }
            if let qrp_data::Publication::Published { .. } =
                ingest.publish().map_err(UpgradeFailure::Data)?
            {
                views += 1;
            }
            on_month(&month[0].1, asked);
        }
        if let Some((last, _)) = asked.checked_sub(1).and_then(|at| wanted.get(at)) {
            record_fields(data_root, *last, &provider.take_fields());
        }
        standard.log();
    }
    Ok(StandardFetch {
        sessions: asked,
        views,
        requests: standard.requests,
    })
}

/// The latest day with a value of the 日本銀行 USD/JPY series: the days from the month
/// [`BOJ_LOOKBACK_DAYS`] before `today` up to `today`.
pub fn check_boj(provider: &Provider, today: Date) -> Result<Date, Failure> {
    let from = Date(today.0 - BOJ_LOOKBACK_DAYS);
    let body = boj_request(provider, from, today)?;
    let invalid = || Rejection::BojInvalidResponse.code().to_owned();
    qrp_data::boj_usdjpy(&body, from, today)
        .map_err(|rejection| rejection.code().to_owned())?
        .last()
        .map(|(date, _)| *date)
        .ok_or_else(invalid)
}

fn data_error(error: qrp_data::Error) -> Failure {
    error.to_string()
}

/// The calendar and TOPIX of `from..=to`, then per TSE session the daily bars, the master and
/// the valuation of that day, each day published as its own view. TOPIX is skipped when the
/// plan does not cover it (400 or 403; Free). A day without any priced row is not published.
/// When a later session has priced rows (in this task or already in the Data Plane), it was
/// a session without trading (2020-10-01, when the exchange halted the whole day) and the
/// task goes on as complete; else the source has not told the day yet and the task fails
/// after the other days (`JQUANTS_DAILY_NOT_AVAILABLE`).
/// When the calendar is answered 400 with the subscription's days (the period begins before
/// them: the subscription's first day moves forward every day), the period is narrowed to
/// those days; the progress keeps the narrowed period (`narrowed`) and the Service log says
/// so. A period wholly outside them fails with `JQUANTS_PERIOD_OUTSIDE_SUBSCRIPTION`. When
/// the skipped days would leave a hole after the Data Plane's fetched days, the task fails
/// with `JQUANTS_PERIOD_GAP` before fetching any day, the hole in `narrowed.gap`.
/// Each session is a step; a day is in `completed_through` once it and every session before
/// it in the period is published.
fn jquants(
    plane: &DataPlane,
    provider: &Provider,
    key: &str,
    from: Date,
    to: Date,
    report: &mut Report<'_>,
) -> Result<(), Failure> {
    let mut on_wait = |wait| {
        let progress = Progress {
            rate_limit_wait: wait,
            ..Progress::default()
        };
        report(progress, None)
    };
    let requested = (from, to);
    let (from, to, calendar) = subscribed_calendar(provider, key, from, to, &mut on_wait)?;
    let mut narrowed = (requested != (from, to)).then_some(Narrowed {
        from,
        to,
        gap: None,
    });
    if requested.0 < from
        && let Some(gap) = hole_before(plane, from)?
    {
        narrowed = narrowed.map(|n| Narrowed {
            gap: Some(gap),
            ..n
        });
        let progress = Progress {
            narrowed,
            ..Progress::default()
        };
        report(progress, None)?;
        return Err(PERIOD_GAP.to_owned());
    }
    let steps = |done, total| Progress {
        narrowed,
        ..Progress::steps(done, total)
    };
    let (from_text, to_text) = (from.to_string(), to.to_string());
    let mut topix_rows = |from_text: &str| {
        jquants_rows_unless(
            provider,
            key,
            "indices/bars/daily/topix",
            &[("from", from_text), ("to", &to_text)],
            &[400, 403],
            &mut on_wait,
        )
        .map(Result::ok)
    };
    // A session before the period whose TOPIX the source had not told yet when its day was
    // fetched is asked for again; if that longer period is not served, the period alone.
    let topix = match topix_hole_before(plane, from)? {
        Some(hole) => {
            eprintln!("quantsdig: TOPIX of {hole} is not held; asked for again from that day");
            match topix_rows(&hole.to_string())? {
                Some(rows) => Some(rows),
                None => topix_rows(&from_text)?,
            }
        }
        None => topix_rows(&from_text)?,
    };
    let investor_types =
        investor_types_rows(plane, provider, key, &from_text, &to_text, &mut on_wait)?;
    // A period that ends before the held days: the calendar of the days between is kept
    // too, so that the calendar has no day missing (docs/spec/data.md §4.4).
    let between = match days_before_held(plane, to)? {
        Some((first, last)) => {
            let (first_text, last_text) = (first.to_string(), last.to_string());
            let rows = jquants_rows(
                provider,
                key,
                "markets/calendar",
                &[("from", &first_text), ("to", &last_text)],
                &mut on_wait,
            )?;
            Some((first, last, rows))
        }
        None => None,
    };
    let mut ingest = plane.ingest().map_err(data_error)?;
    ingest
        .add_calendar(&calendar, from, to)
        .map_err(data_error)?;
    if let Some((first, last, rows)) = between {
        ingest
            .add_calendar(&rows, first, last)
            .map_err(data_error)?;
    }
    if let Some(topix) = topix {
        ingest.add_topix(&topix).map_err(data_error)?;
    }
    if let Some(body) = investor_types {
        let now = crate::clock::now_secs();
        let staged = ingest.add_investor_types(
            &body,
            now.saturating_mul(1_000_000),
            crate::clock::jst_day_hour(now).0,
        );
        match staged {
            Ok(_) => {}
            // The week's rows are left out and the fetch goes on: sealing is off (the
            // relation holds paid data), or the answer is not in the form that is read.
            Err(qrp_data::Error::Rejected(rejection)) => eprintln!(
                "quantsdig: J-Quants {INVESTOR_TYPES} of {from_text} ~ {to_text} not kept ({})",
                rejection.code()
            ),
            Err(error) => return Err(data_error(error)),
        }
    }
    ingest.publish().map_err(data_error)?;
    let sessions = sessions(&calendar);
    let total = sessions.len() as u32;
    // The two sessions before the period, then the period's: a session's `fins` rows are
    // built with the session before it, and that one's again ([`fins_step`]).
    let chain: Vec<Date> = sessions_before(plane, from, 2)?
        .into_iter()
        .chain(sessions.iter().copied())
        .collect();
    let earlier = chain.len() - sessions.len();
    let mut summaries = BTreeMap::new();
    let mut schedules = BTreeMap::new();
    let mut summary_unserved = false;
    let mut standard = StandardPlan::default();
    // Before any session is published, the days before the first session are complete.
    let mut completed_through = None;
    report(steps(0, total), completed_through)?;
    // The first of the sessions without a priced row that no priced session has followed yet.
    let mut unavailable: Option<Date> = None;
    for (done, session) in (1..).zip(sessions) {
        let at = earlier + done as usize - 1;
        let previous = at.checked_sub(1).map(|k| chain[k]);
        let before_previous = at.checked_sub(2).map(|k| chain[k]);
        let day = session.to_string();
        // While a request of this step waits for a 429's re-send, the progress says so.
        let step = steps(done - 1, total);
        let mut on_wait = |wait| {
            let progress = Progress {
                rate_limit_wait: wait,
                ..step
            };
            report(progress, completed_through)
        };
        let bars = jquants_rows(
            provider,
            key,
            "equities/bars/daily",
            &[("date", &day)],
            &mut on_wait,
        )?;
        let mut ingest = plane.ingest().map_err(data_error)?;
        match ingest.add_daily_bars(&bars) {
            Err(qrp_data::Error::Rejected(Rejection::JquantsDailyNotAvailable)) => {
                unavailable.get_or_insert(session);
            }
            result => {
                result.map_err(data_error)?;
                let master = jquants_rows(
                    provider,
                    key,
                    "equities/master",
                    &[("date", &day)],
                    &mut on_wait,
                )?;
                ingest.add_master(&master).map_err(data_error)?;
                let valuation = jquants_rows(
                    provider,
                    key,
                    "equities/valuation",
                    &[("date", &day)],
                    &mut on_wait,
                )?;
                ingest.add_valuation(&valuation).map_err(data_error)?;
                standard.step(provider, key, &mut ingest, session, &mut on_wait)?;
                let step = (session, previous, before_previous);
                if !fins_step(
                    provider,
                    key,
                    &mut ingest,
                    step,
                    (&mut summaries, &mut schedules),
                    &mut on_wait,
                )? && !summary_unserved
                {
                    summary_unserved = true;
                    eprintln!(
                        "quantsdig: J-Quants fins/summary not served for {day}; no fins rows built"
                    );
                }
                ingest.publish().map_err(data_error)?;
                if let Some(first) = unavailable.take() {
                    eprintln!(
                        "quantsdig: J-Quants told no priced row from {first} to the session before {day}; kept as sessions without trading"
                    );
                }
                completed_through = Some(session);
            }
        }
        report(steps(done, total), completed_through)?;
    }
    standard.log();
    if let Some(first) = unavailable {
        // Priced days after it are held already (a fetch of an earlier period): the source
        // told the later days, so these were sessions without trading.
        let held_after = plane
            .open_view()
            .map_err(data_error)?
            .daily_market_coverage()
            .is_some_and(|coverage| coverage.last > to);
        if !held_after {
            return Err(Rejection::JquantsDailyNotAvailable.code().to_owned());
        }
        eprintln!(
            "quantsdig: J-Quants told no priced row from {first} to {to}; kept as sessions without trading"
        );
        report(steps(total, total), Some(to))?;
    }
    Ok(())
}

/// The requests of a session for what the Standard plan adds (docs/spec/data.md §4.17,
/// §4.19): the 信用取引残高 applied for on the day and those published on it, the day's
/// 業種別空売り比率, the 空売り残高報告 and the 日々公表信用取引残高 published on the day, and
/// the day's bars of the indices.
pub const STANDARD_REQUESTS: [(&str, &str); 6] = [
    ("markets/margin-interest", "date"),
    ("markets/margin-interest", "published_date"),
    ("markets/short-ratio", "date"),
    ("markets/short-sale-report", "disc_date"),
    ("markets/margin-alert", "date"),
    ("indices/bars/daily", "date"),
];

/// After this many days in a row whose answer the Data Plane rejects, a request is not asked
/// any more in the fetch: the answers are not of the shape read.
const REJECTED_DAYS_IN_A_ROW_MOST: u32 = 5;

/// What a task has learned about [`STANDARD_REQUESTS`]. A request answered 400 or 403 the
/// first time it is asked is one the plan does not serve (Free, Light) and is not asked
/// again in the task; answered so on a later day, only that day is left out and counted.
/// An answer the Data Plane rejects (a value or a code that is not of the shape read)
/// leaves that day of that request out, with the rejection's code in the log the first
/// time; [`REJECTED_DAYS_IN_A_ROW_MOST`] such days in a row end the request for the task.
/// None of these fails the task or holds back the day's other relations:
/// no evaluation depends on these rows being there.
#[derive(Default)]
struct StandardPlan {
    requests: [StandardRequest; STANDARD_REQUESTS.len()],
}

/// What a fetch has learned of one of [`STANDARD_REQUESTS`].
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct StandardRequest {
    /// Answered with rows or none at least once.
    pub answered: bool,
    /// Not asked any more: refused before any answer, or the answers of
    /// [`REJECTED_DAYS_IN_A_ROW_MOST`] days in a row were rejected.
    pub stopped: bool,
    /// The rows the answers held (a row told by two requests counts twice).
    pub rows: usize,
    /// The days refused after an answer.
    pub days_refused: u32,
    /// The days whose answer was rejected (left out), and how many of them the latest run is.
    pub days_rejected: u32,
    rejected_in_a_row: u32,
}

impl StandardPlan {
    fn step(
        &mut self,
        provider: &Provider,
        key: &str,
        ingest: &mut qrp_data::Ingest<'_>,
        session: Date,
        on_wait: &mut OnWait<'_>,
    ) -> Result<(), Failure> {
        let day = session.to_string();
        for (state, (endpoint, parameter)) in self.requests.iter_mut().zip(STANDARD_REQUESTS) {
            if state.stopped {
                continue;
            }
            let query = [(parameter, day.as_str())];
            let body = match jquants_rows_unless(
                provider,
                key,
                endpoint,
                &query,
                &[400, 403],
                on_wait,
            )? {
                Ok(body) => body,
                Err((status, _)) if state.answered => {
                    state.days_refused += 1;
                    if state.days_refused == 1 {
                        eprintln!(
                            "quantsdig: J-Quants {endpoint}?{parameter}={day} answered HTTP {status}; the day is left out"
                        );
                    }
                    continue;
                }
                Err((status, _)) => {
                    state.stopped = true;
                    eprintln!(
                        "quantsdig: J-Quants {endpoint} ({parameter}) not served (HTTP {status}); not asked in this fetch"
                    );
                    continue;
                }
            };
            state.answered = true;
            let staged = match endpoint {
                "markets/short-ratio" => ingest.add_short_ratio(&body),
                "markets/short-sale-report" => ingest.add_short_sale_report(&body),
                "markets/margin-alert" => ingest.add_margin_alert(&body),
                "indices/bars/daily" => ingest.add_index_bars(&body),
                _ => ingest.add_margin_interest(&body),
            };
            match staged {
                Ok(rows) => {
                    state.rows += rows;
                    state.rejected_in_a_row = 0;
                }
                Err(qrp_data::Error::Rejected(rejection)) => {
                    state.days_rejected += 1;
                    state.rejected_in_a_row += 1;
                    state.stopped = state.rejected_in_a_row >= REJECTED_DAYS_IN_A_ROW_MOST;
                    if state.days_rejected == 1 || state.stopped {
                        // The field and how its value is spelled, never the value.
                        let what = (endpoint == "markets/short-sale-report")
                            .then(|| qrp_data::short_sale_report_refusal(&body))
                            .flatten()
                            .map(|what| format!(": {what}"))
                            .unwrap_or_default();
                        eprintln!(
                            "quantsdig: J-Quants {endpoint}?{parameter}={day} rejected ({}{what}); {}",
                            rejection.code(),
                            if state.stopped {
                                "not asked again in this fetch"
                            } else {
                                "the day is left out"
                            }
                        );
                    }
                }
                Err(error) => return Err(data_error(error)),
            }
        }
        Ok(())
    }

    /// One line per request that was answered: how many rows it gave over the task.
    fn log(&self) {
        for (state, (endpoint, parameter)) in self.requests.iter().zip(STANDARD_REQUESTS) {
            if state.answered {
                eprintln!(
                    "quantsdig: J-Quants {endpoint} ({parameter}): {} rows, {} days refused, {} days rejected",
                    state.rows, state.days_refused, state.days_rejected
                );
            }
        }
    }
}

/// Stages the `fins` rows of `session` and of its previous session, built again from the
/// `fins/summary` and `fins/earnings-date` answers of every day from the session before that
/// through `session` (案A, docs/spec/data.md §4.10, §4.12): so the evening's 速報 of one day is replaced by the
/// night's 確報 at the next session's fetch. The answers are kept in `summaries` for the
/// next session's step, and the days before this step's first day dropped. Without a
/// previous session (the first fetched) only `session`'s rows are built; without the one
/// before it, only those of `session` from its previous session on. `false` when a day is
/// answered 400 or 403 (the plan does not serve it): no row is built then.
fn fins_step(
    provider: &Provider,
    key: &str,
    ingest: &mut qrp_data::Ingest<'_>,
    (session, previous, before_previous): (Date, Option<Date>, Option<Date>),
    (summaries, schedules): (&mut Answers, &mut Answers),
    on_wait: &mut OnWait<'_>,
) -> Result<bool, Failure> {
    let first = before_previous.or(previous).unwrap_or(session);
    summaries.retain(|day, _| *day >= first);
    schedules.retain(|day, _| *day >= first);
    for day in (first.0..=session.0).map(Date) {
        let text = day.to_string();
        for (endpoint, answers) in [
            ("fins/summary", &mut *summaries),
            ("fins/earnings-date", &mut *schedules),
        ] {
            if answers.contains_key(&day) {
                continue;
            }
            let body = jquants_rows_unless(
                provider,
                key,
                endpoint,
                &[("date", &text)],
                &[400, 403],
                on_wait,
            )?;
            answers.insert(day, body.ok());
        }
    }
    let Some(bodies) = summaries
        .values()
        .map(Option::as_deref)
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(false);
    };
    let mut steps = Vec::with_capacity(2);
    if let (Some(previous), Some(before_previous)) = (previous, before_previous) {
        steps.push((previous, Some(before_previous)));
    }
    steps.push((session, previous));
    // The days the plan does not serve `fins/earnings-date` for hold no schedule.
    let schedule_bodies: Vec<&[u8]> = schedules.values().filter_map(|b| b.as_deref()).collect();
    ingest
        .add_fins(&bodies, &schedule_bodies, &steps)
        .map_err(data_error)?;
    Ok(true)
}

/// The answers of one endpoint by day (`None`: the plan does not serve the day).
type Answers = BTreeMap<Date, Option<Vec<u8>>>;

/// How many sessions before a fetched period are looked at for a session whose TOPIX is not
/// held ([`topix_hole_before`]).
const TOPIX_SESSIONS_LOOKED_BACK: usize = 20;

/// The earliest of the last [`TOPIX_SESSIONS_LOOKED_BACK`] sessions before `from` (of the Data
/// Plane's calendar) that has no TOPIX row, when TOPIX is held for another of them (a plan that does
/// not serve TOPIX holds none: nothing to ask again). TOPIX is asked once per fetch for
/// the fetch's period, so a day the source told late would otherwise never be asked again.
fn topix_hole_before(plane: &DataPlane, from: Date) -> Result<Option<Date>, Failure> {
    let sessions = sessions_before(plane, from, TOPIX_SESSIONS_LOOKED_BACK)?;
    let Some(first) = sessions.first().copied() else {
        return Ok(None);
    };
    let view = plane.open_view().map_err(data_error)?;
    let before = Date(from.0 - 1);
    let held: HashSet<i32> = view
        .index_topix(first, before)
        .iter()
        .flat_map(|chunk| qrp_data::TopixColumns::new(chunk).session_dates.to_vec())
        .collect();
    Ok(sessions
        .into_iter()
        .find(|session| !held.is_empty() && !held.contains(&session.0)))
}

/// The days after `to` and before the first day of the Data Plane's calendar, when there
/// are any: a fetch of a period earlier than the held days would leave them out of the
/// calendar, and no evaluation reads a calendar with a day missing
/// (`DSL_UNRESOLVED_CALENDAR`).
fn days_before_held(plane: &DataPlane, to: Date) -> Result<Option<(Date, Date)>, Failure> {
    let view = plane.open_view().map_err(data_error)?;
    let held = view
        .calendar(Date(i32::MIN + 1), Date(i32::MAX))
        .iter()
        .filter_map(|chunk| CalendarColumns::new(chunk).session_dates.first().copied())
        .min();
    Ok(held
        .filter(|held| *held > to.0 + 1)
        .map(|held| (Date(to.0 + 1), Date(held - 1))))
}

/// The last `n` sessions of the Data Plane's calendar before `day`, in date order.
fn sessions_before(plane: &DataPlane, day: Date, n: usize) -> Result<Vec<Date>, Failure> {
    let view = plane.open_view().map_err(data_error)?;
    let mut found = Vec::with_capacity(n);
    for chunk in view
        .calendar(Date(i32::MIN + 1), Date(day.0 - 1))
        .iter()
        .rev()
    {
        let columns = CalendarColumns::new(chunk);
        for (date, division) in columns.session_dates.iter().zip(columns.division).rev() {
            if found.len() == n {
                break;
            }
            if matches!(division, 1 | 2) {
                found.push(Date(*date));
            }
        }
    }
    found.reverse();
    Ok(found)
}

/// The TSE sessions (`HolDiv` 1 or 2) of a calendar body the Data Plane has validated.
fn sessions(calendar: &[u8]) -> Vec<Date> {
    let body: Value = serde_json::from_slice(calendar).unwrap_or_default();
    let mut days: Vec<Date> = body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| matches!(row["HolDiv"].as_str(), Some("1" | "2")))
        .filter_map(|row| row["Date"].as_str().and_then(Date::parse))
        .collect();
    days.sort();
    days
}

/// The calendar of `from..=to` and the period it covers: `from..=to`, or, when J-Quants
/// answers 400 with the subscription's days, the part of the period inside them.
fn subscribed_calendar(
    provider: &Provider,
    key: &str,
    from: Date,
    to: Date,
    on_wait: &mut OnWait<'_>,
) -> Result<(Date, Date, Vec<u8>), Failure> {
    let calendar = |from: Date, to: Date, on_wait: &mut OnWait<'_>| {
        let (from_text, to_text) = (from.to_string(), to.to_string());
        jquants_rows_unless(
            provider,
            key,
            "markets/calendar",
            &[("from", &from_text), ("to", &to_text)],
            &[400],
            on_wait,
        )
    };
    let body = match calendar(from, to, on_wait)? {
        Ok(body) => return Ok((from, to, body)),
        Err((_, body)) => body,
    };
    let covered = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|body| body["message"].as_str().and_then(covered_dates));
    let Some((start, end)) = covered else {
        return Err(provider.failure("HTTP_400"));
    };
    let (first, last) = (from.max(start), to.min(end));
    if (first, last) == (from, to) {
        return Err(provider.failure("HTTP_400"));
    }
    if first > last {
        return Err(PERIOD_OUTSIDE_SUBSCRIPTION.to_owned());
    }
    eprintln!(
        "quantsdig: J-Quants subscription covers {start} ~ {end}; fetching {first} ~ {last} of {from} ~ {to}"
    );
    match calendar(first, last, on_wait)? {
        Ok(body) => Ok((first, last, body)),
        Err(_) => Err(provider.failure("HTTP_400")),
    }
}

/// The weekly trading by type of investor (docs/spec/data.md §4.26).
const INVESTOR_TYPES: &str = "equities/investor-types";

/// The `equities/investor-types` rows published in `from..=to`; while the Data Plane holds
/// none, every week the subscription serves up to `to` (one request, the first time).
/// `None` when the plan does not serve them (400 or 403) and while the Data Plane's sealing
/// is off.
fn investor_types_rows(
    plane: &DataPlane,
    provider: &Provider,
    key: &str,
    from: &str,
    to: &str,
    on_wait: &mut OnWait<'_>,
) -> Result<Option<Vec<u8>>, Failure> {
    // The relation holds paid data: without sealing nothing would be kept, so nothing is asked.
    if !plane.sealed() {
        return Ok(None);
    }
    let held = plane
        .open_view()
        .map_err(data_error)?
        .declared(qrp_data::INVESTOR_TYPES_RELATION)
        .is_some();
    if !held
        && let Ok(body) = jquants_rows_unless(
            provider,
            key,
            INVESTOR_TYPES,
            &[("to", to)],
            &[400, 403],
            on_wait,
        )?
    {
        return Ok(Some(body));
    }
    jquants_rows_unless(
        provider,
        key,
        INVESTOR_TYPES,
        &[("from", from), ("to", to)],
        &[400, 403],
        on_wait,
    )
    .map(Result::ok)
}

/// A J-Quants task's period lies wholly outside the subscription's days.
pub const PERIOD_OUTSIDE_SUBSCRIPTION: &str = "JQUANTS_PERIOD_OUTSIDE_SUBSCRIPTION";
/// Narrowing a J-Quants task's period to the subscription's days would leave a hole after
/// the Data Plane's fetched days.
pub const PERIOD_GAP: &str = "JQUANTS_PERIOD_GAP";

/// The weekdays between the Data Plane's last fetched day and `first`, when the Data Plane's
/// fetched days all lie before `first` and some weekday lies between (holidays count: the
/// calendar of those days cannot be fetched).
fn hole_before(plane: &DataPlane, first: Date) -> Result<Option<Gap>, Failure> {
    let view = plane.open_view().map_err(data_error)?;
    let Some(coverage) = view.daily_market_coverage() else {
        return Ok(None);
    };
    if coverage.last >= first {
        return Ok(None);
    }
    // 1970-01-01 (day 0) was a Thursday: weekday 0..=4 is Monday..Friday.
    let mut weekdays = (coverage.last.0 + 1..first.0).filter(|d| (d + 3).rem_euclid(7) < 5);
    Ok(weekdays.next().map(|from| Gap {
        from: Date(from),
        to: Date(weekdays.next_back().unwrap_or(from)),
    }))
}

/// Every page of a J-Quants request, joined into one `{"data": [...]}` body.
fn jquants_rows(
    provider: &Provider,
    key: &str,
    endpoint: &str,
    query: &[(&str, &str)],
    on_wait: &mut OnWait<'_>,
) -> Result<Vec<u8>, Failure> {
    jquants_rows_unless(provider, key, endpoint, query, &[], on_wait)
        .map(|body| body.expect("no status is skipped"))
}

/// Like `jquants_rows`, but the status and body of the first page when it is answered with
/// one of `skipped`.
#[allow(clippy::type_complexity)]
fn jquants_rows_unless(
    provider: &Provider,
    key: &str,
    endpoint: &str,
    query: &[(&str, &str)],
    skipped: &[u16],
    on_wait: &mut OnWait<'_>,
) -> Result<Result<Vec<u8>, (u16, Vec<u8>)>, Failure> {
    let invalid = || Rejection::JquantsInvalidResponse.code().to_owned();
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut next: Option<String> = None;
    loop {
        let mut page_query = query.to_vec();
        if let Some(token) = &next {
            page_query.push(("pagination_key", token));
        }
        let body =
            match provider.get_answer(endpoint, &page_query, Some(("x-api-key", key)), on_wait)? {
                (200, body) => body,
                (status, body) if next.is_none() && skipped.contains(&status) => {
                    return Ok(Err((status, body)));
                }
                (status, _) => return Err(provider.failure(&format!("HTTP_{status}"))),
            };
        let mut page: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
        match page.get_mut("data").map(Value::take) {
            Some(Value::Array(data)) => rows.extend(data),
            _ => return Err(invalid()),
        }
        next = match page.get("pagination_key") {
            None | Some(Value::Null) => None,
            Some(Value::String(token)) if token.is_empty() => None,
            Some(Value::String(token)) if seen.len() < MAX_PAGES && seen.insert(token.clone()) => {
                Some(token.clone())
            }
            Some(_) => return Err(invalid()),
        };
        if next.is_none() {
            let body = json!({ "data": rows }).to_string().into_bytes();
            provider
                .fields
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .count(endpoint, &body);
            return Ok(Ok(body));
        }
    }
}

/// How far before a requested period a 日本銀行 request starts (and how far back the check
/// looks): a request starts at least a month earlier, so that a period of days not yet
/// published still has days in the answer.
const BOJ_LOOKBACK_DAYS: i32 = 40;

/// One `getDataCode` request for `FXERD04` covering the months of `from..=to`.
fn boj_request(provider: &Provider, from: Date, to: Date) -> Result<Vec<u8>, Failure> {
    let month = |day: Date| day.to_string()[..7].replace('-', "");
    let (start, end) = (month(from), month(to));
    provider.get(
        "getDataCode",
        &[
            ("format", "json"),
            ("lang", "jp"),
            ("db", "FM08"),
            ("startDate", &start),
            ("endDate", &end),
            ("code", qrp_data::USDJPY_SERIES),
        ],
        None,
        &mut unreported,
    )
}

/// The USD/JPY rate of `from..=to`, one request per calendar year (each starting
/// [`BOJ_LOOKBACK_DAYS`] earlier), published together.
fn boj(
    plane: &DataPlane,
    provider: &Provider,
    from: Date,
    to: Date,
    report: &mut Report<'_>,
) -> Result<(), Failure> {
    let year = |day: Date| day.to_string()[..4].parse::<i32>().expect("a year");
    let years: Vec<i32> = (year(from)..=year(to)).collect();
    let total = years.len() as u32;
    report(Progress::steps(0, total), None)?;
    let mut ingest = plane.ingest().map_err(data_error)?;
    for (done, y) in years.iter().enumerate() {
        let first = from.max(Date::parse(&format!("{y}-01-01")).expect("a day"));
        let last = to.min(Date::parse(&format!("{y}-12-31")).expect("a day"));
        let body = boj_request(provider, Date(first.0 - BOJ_LOOKBACK_DAYS), last)?;
        ingest
            .add_boj_usdjpy(&body, first, last)
            .map_err(data_error)?;
        report(Progress::steps(done as u32 + 1, total), None)?;
    }
    ingest.publish().map_err(data_error)?;
    report(Progress::steps(total, total), Some(to))
}
