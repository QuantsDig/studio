//! Following the currency bars minute by minute (stage 4 of the minute view, the user's
//! permission 2026-11-25 「動かす」): while `<home>/fx-follow` names a provider and a pair on a
//! line (`gmo-fx USD_JPY`), the Service asks that provider every minute for the bars it has
//! made final since the last fetch, appends them to `fx_bar_m1` (the same path as
//! `/api/providers/{name}/history` with `fetch`, so the stored form does not change), and the
//! pair's signals, when on, look at the new bars (fx_watch.rs; nothing is ordered).
//!
//! - The screen reads and writes the same file (`GET`/`PUT /api/fx/follow`, the user's decision
//!   2026-11-27: from the screen, even if there is a settings file): a `PUT` with `human_confirmed`
//!   is the person's confirmation as writing the file is, and is followed from the next round
//!   without starting the Service again. No pair turns following off (the file is removed).
//!   A pair the `PUT` adds is fetched at once (the user 2026-12-06: 「設定でペアを選んだ時から取得を
//!   流してほしい」), on the rounds' own thread, so that two fetches of a pair never overlap.
//! - The file is read when the Service starts; absent means off. A line that is not a provider
//!   and a pair of the table stops the Service from starting, so a typo is not mistaken for off.
//!   Writing the file is the person's confirmation of the fetch (`human_confirmed`); the terms
//!   of the dataset must have been confirmed by hand before (the first fetch).
//! - A line `every <minutes>` (one of [`EVERY`]; absent means 1) sets how often a round is run:
//!   at the minutes of the hour that are its multiples (the user's decision 2026-11-27, 「15分
//!   くらいでローテーション」: the bars made from the live rates are read meanwhile, so the
//!   source's own need not come each minute).
//! - Each round, at [`AT_SECOND`] past its minute, the pairs are fetched one after another. A fetch that
//!   is not done (the Service was off for a while) is asked again at once, up to [`CATCH_UP`]
//!   batches in one minute.
//! - Each round writes one line `fx_follow` to the currency log (fx/log): the pair, the status,
//!   the rows, the view, the batches and the milliseconds; never a price.
//!
//! The 1-minute bars of the crypto symbols are followed in the same way ([`CRYPTO`]): a file of
//! their own, `<home>/crypto-follow` (`gmo-coin BTC_JPY`), rounds on a thread of their own,
//! `GET`/`PUT /api/crypto/follow`, and the lines `crypto_follow`. A Service that does not know
//! the file leaves it alone, which a crypto line in `fx-follow` would not allow (such a line
//! stops an earlier Service from starting). The symbol's signals, when on, look at the new
//! bars (crypto_watch.rs; nothing is ordered).

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::http::Response;

/// The second of each minute the round starts at: past the provider's lag to make a bar final.
pub const AT_SECOND: u64 = 10;
/// The most batches of one pair in one round (a catch-up after the Service was off).
const CATCH_UP: usize = 30;

/// The minutes between rounds a file may ask for: those that divide an hour.
pub const EVERY: [u64; 12] = [1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30, 60];

/// What is followed, and where it is written: the currency pairs ([`FX`]) or the crypto
/// symbols ([`CRYPTO`]). The two differ in nothing else.
#[derive(Debug, PartialEq, Eq)]
pub struct Kind {
    /// The file's name in the home, which is also the name of the rounds' thread.
    pub file: &'static str,
    /// What the history fetch is asked for: the market and the dataset of the 1-minute bars.
    pub market: &'static str,
    pub dataset: &'static str,
    /// The symbols a line may name.
    symbols: &'static [&'static str],
    example: &'static str,
    heading: &'static str,
    /// The event of a round's line; a change's is this and `_set`.
    event: &'static str,
    invalid: &'static str,
    not_written: &'static str,
}

pub static FX: Kind = Kind {
    file: "fx-follow",
    market: "FX",
    dataset: "fx.m1",
    symbols: &qrp_data::FX_REAL_PAIRS,
    example: "gmo-fx USD_JPY",
    heading: "# 為替の公式の1分足の取り込み（画面「データ」から書いたもの）\n",
    event: "fx_follow",
    invalid: "INVALID_FX_FOLLOW",
    not_written: "FX_FOLLOW_NOT_WRITTEN",
};

pub static CRYPTO: Kind = Kind {
    file: "crypto-follow",
    market: "CRYPTO",
    dataset: "crypto.m1",
    symbols: &qrp_data::CRYPTO_SYMBOLS,
    example: "gmo-coin BTC_JPY",
    heading: "# 暗号資産の1分足の取り込み（画面から書いたもの）\n",
    event: "crypto_follow",
    invalid: "INVALID_CRYPTO_FOLLOW",
    not_written: "CRYPTO_FOLLOW_NOT_WRITTEN",
};

/// What a file names: (provider, pair) in the file's order, and the minutes between rounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Follow {
    pub pairs: Vec<(String, &'static str)>,
    pub every: u64,
}

impl Follow {
    /// What the text of `fx-follow` names.
    #[cfg(test)]
    pub fn parse(text: &str) -> Result<Follow, String> {
        Follow::parse_of(&FX, text)
    }

    /// What the text of `kind`'s file names.
    pub fn parse_of(kind: &Kind, text: &str) -> Result<Follow, String> {
        let (file, example) = (kind.file, kind.example);
        let mut pairs = Vec::new();
        let mut every = None;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut words = line.split_whitespace();
            if line.starts_with("every ") || line == "every" {
                let minutes = words.nth(1).and_then(|w| w.parse::<u64>().ok());
                let (Some(minutes), None, None) = (minutes, words.next(), every) else {
                    return Err(format!(
                        "{file}: {line:?}: write `every <minutes>` once, like `every 15`"
                    ));
                };
                if !EVERY.contains(&minutes) {
                    return Err(format!(
                        "{file}: every {minutes}: the minutes are one of {EVERY:?}"
                    ));
                }
                every = Some(minutes);
                continue;
            }
            let (Some(provider), Some(pair), None) = (words.next(), words.next(), words.next())
            else {
                return Err(format!(
                    "{file}: {line:?}: write a provider and a pair, like `{example}`"
                ));
            };
            let Some(pair) = kind.symbols.iter().copied().find(|p| *p == pair) else {
                return Err(format!("{file}: {pair:?} is not a pair of the table"));
            };
            if !provider
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err(format!("{file}: {provider:?} is not a provider name"));
            }
            if pairs.iter().any(|(_, p)| *p == pair) {
                return Err(format!("{file}: {pair} is named twice"));
            }
            pairs.push((provider.to_owned(), pair));
        }
        if pairs.is_empty() {
            return Err(format!(
                "{file}: no pair (delete the file to turn following off)"
            ));
        }
        Ok(Follow {
            pairs,
            every: every.unwrap_or(1),
        })
    }

    pub fn describe(&self) -> String {
        let pairs = self
            .pairs
            .iter()
            .map(|(provider, pair)| format!("{pair} ({provider})"))
            .collect::<Vec<_>>()
            .join(", ");
        match self.every {
            1 => pairs,
            every => format!("{pairs}, every {every} minutes"),
        }
    }
}

impl Follow {
    /// The text of `kind`'s file of this.
    pub fn text(&self, kind: &Kind) -> String {
        let mut text = String::from(kind.heading);
        if self.every != 1 {
            text.push_str(&format!("every {}\n", self.every));
        }
        for (provider, pair) in &self.pairs {
            text.push_str(&format!("{provider} {pair}\n"));
        }
        text
    }
}

/// What is followed now, shared by the rounds and the screen, and the file it is kept in.
pub struct Settings {
    kind: &'static Kind,
    file: PathBuf,
    now: Mutex<Option<Follow>>,
    /// The last round's line of each pair (no price in them); while a pair is fetched, its
    /// line so far (`going: true`).
    last: Mutex<Vec<Value>>,
    /// The pairs a `PUT` added, to be fetched at once by the rounds' thread, which `wake` wakes.
    added: Mutex<Vec<(String, &'static str)>>,
    /// The pairs a `PUT` added whose first round has not come to its end (its batches may not
    /// have begun): their history is being taken in, whatever `last` holds.
    starting: Mutex<Vec<&'static str>>,
    wake: Condvar,
}

/// What the rounds of the currency pairs say to those who read the bars of a pair
/// ([`following`], [`round_ended`], [`round_state`]): which pairs are followed under a data
/// root and how often, and when a pair's last round ended. Kept in the process: a Service
/// that starts again knows nothing of the rounds before, and nothing is written.
static ROUNDS: Mutex<Vec<Rounded>> = Mutex::new(Vec::new());

struct Rounded {
    root: PathBuf,
    pair: String,
    every: u64,
    /// When the pair's last round ended (UTC ms, the process's clock), in any way.
    ended: Option<i64>,
    /// How far the bars were asked for by the rounds, the provider saying they are final up to
    /// there (UTC ms, the provider's own times): a minute before it with no bar stored has none
    /// at the source, and none will come (the fetch does not ask it again).
    through: Option<i64>,
}

/// The currency pairs followed under `root`, a round every `every` minutes: the others are
/// no longer followed. A pair that stays keeps the end of its last round.
pub fn following(root: &std::path::Path, pairs: &[&str], every: u64) {
    let mut rounds = lock(&ROUNDS);
    rounds.retain(|r| r.root != root || pairs.contains(&r.pair.as_str()));
    for pair in pairs {
        match rounds
            .iter_mut()
            .find(|r| r.root == root && r.pair == *pair)
        {
            Some(known) => known.every = every,
            None => rounds.push(Rounded {
                root: root.to_owned(),
                pair: (*pair).to_owned(),
                every,
                ended: None,
                through: None,
            }),
        }
    }
}

/// A round of `pair` under `root` ended at `at` (ms): whatever it did (stored what it
/// fetched, failed, or stopped at its batches' limit).
pub fn round_ended(root: &std::path::Path, pair: &str, at: i64) {
    if let Some(known) = lock(&ROUNDS)
        .iter_mut()
        .find(|r| r.root == root && r.pair == pair)
    {
        known.ended = Some(at);
    }
}

/// A batch of `pair` under `root` stored what it found and the provider's bars are final up to
/// `through` (UTC ms): the minutes before it are not asked again.
pub fn round_reached(root: &std::path::Path, pair: &str, through: i64) {
    if let Some(known) = lock(&ROUNDS)
        .iter_mut()
        .find(|r| r.root == root && r.pair == pair)
    {
        known.through = Some(known.through.map_or(through, |t| t.max(through)));
    }
}

/// How far the rounds of `pair` under `root` have asked for bars, the source saying they are
/// final up to there (UTC ms); none where the pair is not followed or no round has answered.
pub fn round_through(root: &std::path::Path, pair: &str) -> Option<i64> {
    lock(&ROUNDS)
        .iter()
        .find(|r| r.root == root && r.pair == pair)
        .and_then(|r| r.through)
}

/// How often a round of `pair` is run under `root` (minutes) and when the last one ended; none
/// where the pair is not followed.
pub fn round_state(root: &std::path::Path, pair: &str) -> Option<(u64, Option<i64>)> {
    lock(&ROUNDS)
        .iter()
        .find(|r| r.root == root && r.pair == pair)
        .map(|r| (r.every, r.ended))
}

/// How far the history of a pair that is being taken in has come ([`Settings::catching_up`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    /// Not a batch has answered yet.
    Nothing,
    /// The bars before this instant (UTC seconds) are in; the fetch goes on from it.
    Through(i64),
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Settings {
    /// The currency pairs' settings, kept in `file`.
    pub fn new(file: PathBuf, follow: Option<Follow>) -> Arc<Settings> {
        Settings::of(&FX, file, follow)
    }

    pub fn of(kind: &'static Kind, file: PathBuf, follow: Option<Follow>) -> Arc<Settings> {
        Arc::new(Settings {
            kind,
            file,
            now: Mutex::new(follow),
            last: Mutex::new(Vec::new()),
            added: Mutex::new(Vec::new()),
            starting: Mutex::new(Vec::new()),
            wake: Condvar::new(),
        })
    }

    pub fn get(&self) -> Option<Follow> {
        lock(&self.now).clone()
    }

    /// Waits up to `most` for pairs a `PUT` added, and takes them.
    fn wait_added(&self, most: Duration) -> Vec<(String, &'static str)> {
        let added = lock(&self.added);
        let (mut added, _) = self
            .wake
            .wait_timeout_while(added, most, |added| added.is_empty())
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *added)
    }

    /// Whether the history of `pair` is being taken in, and how far it has come: a pair the
    /// screen just added whose first round is not over, or one whose last batch answered that
    /// more is to come (`done: false` with a 200). The bars are taken oldest first, so a trial
    /// whose period ends after what has come reads bars that are not all there (旧Issue 1858);
    /// the fetch of a pair that failed, stopped or is through is not waited for.
    pub fn catching_up(&self, pair: &str) -> Option<Reach> {
        let last = lock(&self.last).iter().find(|l| l["pair"] == pair).cloned();
        let reach = |line: &Value| match line["through"]
            .as_str()
            .and_then(qrp_provider::time::parse_rfc3339_utc)
        {
            Some(seconds) => Reach::Through(seconds),
            None => Reach::Nothing,
        };
        let followed = self
            .get()
            .is_some_and(|f| f.pairs.iter().any(|(_, p)| *p == pair));
        if !followed {
            return None;
        }
        match last {
            Some(line) if line["status"] == 200 && line["done"] == Value::Bool(false) => {
                Some(reach(&line))
            }
            _ => self.is_starting(pair).then_some(Reach::Nothing),
        }
    }

    fn is_starting(&self, pair: &str) -> bool {
        lock(&self.starting).contains(&pair)
    }

    pub(crate) fn noted(&self, line: &Value) {
        let mut last = lock(&self.last);
        last.retain(|l| l["pair"] != line["pair"]);
        last.push(line.clone());
    }

    /// What the screen needs of one symbol's fetch in one look (`GET /api/crypto/symbols`, Issue
    /// 旧番号 1990): `{on, provider, every, last}`. `on` is false when the symbol is not on a line of
    /// the file (the fetch of its minute bars is off: its last bar stays where it was), and
    /// `provider` and `every` (minutes) are null then; `last` is the line of the symbol's last
    /// round (status, code, rows, `through`, times: no price), null before one.
    pub fn status_of(&self, symbol: &str) -> Value {
        let follow = self.get();
        let line = follow
            .as_ref()
            .and_then(|f| f.pairs.iter().find(|(_, pair)| *pair == symbol));
        let last = lock(&self.last)
            .iter()
            .find(|l| l["pair"] == symbol)
            .cloned()
            .unwrap_or(Value::Null);
        json!({
            "on": line.is_some(),
            "provider": line.map(|(provider, _)| provider),
            "every": line.and_then(|_| follow.as_ref().map(|f| f.every)),
            "last": if line.is_some() { last } else { Value::Null },
        })
    }

    fn json(&self) -> Value {
        let follow = self.get();
        let pairs: Vec<Value> = follow
            .iter()
            .flat_map(|f| &f.pairs)
            .map(|(provider, pair)| {
                let last = lock(&self.last)
                    .iter()
                    .find(|l| l["pair"] == *pair)
                    .cloned()
                    .unwrap_or(Value::Null);
                json!({"provider": provider, "pair": pair, "last": last})
            })
            .collect();
        json!({
            "on": follow.is_some(),
            "every": follow.as_ref().map_or(1, |f| f.every),
            "pairs": pairs,
            "every_choices": EVERY,
            "pair_choices": self.kind.symbols,
        })
    }

    /// `GET /api/fx/follow`: `{on, every, pairs: [{provider, pair, last}], every_choices,
    /// pair_choices}`. `last` is the pair's line of the last round (status, rows, times), or
    /// null before one.
    pub fn read(&self) -> Result<Response, Response> {
        Ok(Response::json(200, &self.json()))
    }

    /// `PUT /api/fx/follow` `{human_confirmed: true, every, pairs: [{provider, pair}]}`: what
    /// is followed from the next round on, written to the file. An empty `pairs` turns
    /// following off and removes the file. Answers as `GET`.
    pub fn put(&self, body: &Value, log: &dyn Fn(Value)) -> Result<Response, Response> {
        let refused = |code: &str, message: &str| Response::error(400, code, message);
        if body["human_confirmed"] != Value::Bool(true) {
            return Err(refused(
                "HUMAN_CONFIRMATION_REQUIRED",
                "human_confirmed: true が必要です（取り込みを始める・変える確認です）",
            ));
        }
        let invalid = |message: &str| refused(self.kind.invalid, message);
        let every = match &body["every"] {
            Value::Null => 1,
            value => value
                .as_u64()
                .filter(|every| EVERY.contains(every))
                .ok_or_else(|| invalid(&format!("every は {EVERY:?} のどれかです（分）")))?,
        };
        let rows = body["pairs"].as_array().ok_or_else(|| {
            invalid("pairs は {provider, pair} の並びです（空なら取り込みを止めます）")
        })?;
        let mut text = format!("every {every}\n");
        for row in rows {
            let (Some(provider), Some(pair)) = (row["provider"].as_str(), row["pair"].as_str())
            else {
                return Err(invalid("pairs の1つずつは {provider, pair} です"));
            };
            if provider.split_whitespace().count() != 1 || pair.split_whitespace().count() != 1 {
                return Err(invalid("provider と pair は空白のない名前です"));
            }
            text.push_str(&format!("{provider} {pair}\n"));
        }
        let follow = match rows.is_empty() {
            true => None,
            false => Some(Follow::parse_of(self.kind, &text).map_err(|error| invalid(&error))?),
        };
        let failed = |error: std::io::Error| {
            Response::error(
                500,
                self.kind.not_written,
                &format!("{} に書けません: {error}", self.file.display()),
            )
        };
        // Held over the write: the file and what the rounds read change together.
        let mut now = lock(&self.now);
        match &follow {
            Some(follow) => {
                let partial = self.file.with_extension("partial");
                std::fs::write(&partial, follow.text(self.kind))
                    .and_then(|()| std::fs::rename(&partial, &self.file))
                    .map_err(failed)?;
            }
            None => match std::fs::remove_file(&self.file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(failed(error));
                }
                _ => {}
            },
        }
        // The pairs that were not followed before: fetched at once, not at the next round.
        let before: Vec<&str> = now.iter().flat_map(|f| &f.pairs).map(|(_, p)| *p).collect();
        let added: Vec<(String, &'static str)> = follow
            .iter()
            .flat_map(|f| &f.pairs)
            .filter(|(_, pair)| !before.contains(pair))
            .cloned()
            .collect();
        log(json!({
            "event": format!("{}_set", self.kind.event),
            "pairs": follow.iter().flat_map(|f| &f.pairs).map(|(_, pair)| *pair).collect::<Vec<_>>(),
            "every": follow.as_ref().map(|f| f.every),
        }));
        *now = follow;
        drop(now);
        if !added.is_empty() {
            lock(&self.starting).extend(added.iter().map(|(_, pair)| *pair));
            lock(&self.added).extend(added);
            self.wake.notify_one();
        }
        self.read()
    }
}

/// Whether a round is run in the minute of `now_ms`: the minutes that are multiples of `every`.
pub fn is_round(now_ms: u64, every: u64) -> bool {
    (now_ms / 60_000).is_multiple_of(every.max(1))
}

/// How long to wait from `now_ms` (UTC ms) to the next [`AT_SECOND`] of a minute that is a
/// multiple of `every` minutes of the hour.
pub fn until_next(now_ms: u64, every: u64) -> Duration {
    let (at, span) = (AT_SECOND * 1000, every.max(1) * 60_000);
    let into = now_ms % span;
    let wait = if into < at {
        at - into
    } else {
        span - into + at
    };
    Duration::from_millis(wait)
}

/// One fetch of `pair`: the answer of the history fetch (status, body).
pub type Fetch<'a> = &'a dyn Fn(&str, &str) -> (u16, Value);

/// One round: every pair fetched until done (or [`CATCH_UP`] batches), one log line per pair.
/// `going` is given the pair's line so far after each batch (`going: true`), `log` the line
/// when the pair is through. A line says where the fetch reached (`through`, a time).
pub fn round(
    kind: &Kind,
    follow: &Follow,
    fetch: Fetch<'_>,
    log: &dyn Fn(Value),
    going: &dyn Fn(Value),
) {
    for (provider, pair) in &follow.pairs {
        let started = Instant::now();
        let (mut rows, mut batches, mut view, mut status, mut code) = (0, 0, Value::Null, 0, None);
        let mut done = false;
        let mut through = Value::Null;
        let line =
            |status, code: &Option<String>, rows, view: &Value, batches, done, through: &Value| {
                json!({
                    "event": kind.event, "provider": provider, "pair": pair, "status": status,
                    "code": code, "rows": rows, "view": view, "batches": batches, "done": done,
                    "through": through, "elapsed_ms": started.elapsed().as_millis() as u64,
                })
            };
        while batches < CATCH_UP && !done {
            let (answered, body) = fetch(provider, pair);
            batches += 1;
            status = answered;
            if answered != 200 {
                code = body["error"]["code"].as_str().map(str::to_owned);
                break;
            }
            rows += body["rows"].as_u64().unwrap_or(0);
            if body["view"].is_number() {
                view = body["view"].clone();
            }
            done = body["done"] != Value::Bool(false);
            if body["through"].is_string() {
                through = body["through"].clone();
            }
            if !done {
                let mut so_far = line(status, &code, rows, &view, batches, done, &through);
                so_far["going"] = json!(true);
                going(so_far);
            }
        }
        log(line(status, &code, rows, &view, batches, done, &through));
    }
}

/// Runs the rounds on a thread of their own for as long as the Service runs: each minute it
/// looks at what is followed then (the screen may have changed it) and runs a round when the
/// minute is one of its rounds.
pub fn spawn(settings: Arc<Settings>, app: Arc<crate::api::App>, data_root: std::path::PathBuf) {
    let spawned = std::thread::Builder::new()
        .name(settings.kind.file.into())
        .spawn(move || {
            let kind = settings.kind;
            let log = |line: Value| {
                settings.noted(&line);
                // A round of the pair is over (not a batch of it): what reads the pair's
                // bars may stop waiting for its history.
                if kind.market == "FX"
                    && let Some(pair) = line["pair"].as_str()
                {
                    if line["status"] == 200
                        && let Some(through) = line["through"]
                            .as_str()
                            .and_then(qrp_provider::time::parse_rfc3339_utc)
                    {
                        round_reached(&data_root, pair, through * 1000);
                    }
                    round_ended(&data_root, pair, crate::clock::now_millis() as i64);
                }
                crate::fx_view::fx_log(&data_root, line)
            };
            let going = |line: Value| settings.noted(&line);
            loop {
                if kind.market == "FX" {
                    let follow = settings.get();
                    let pairs: Vec<&str> = follow
                        .iter()
                        .flat_map(|f| f.pairs.iter().map(|(_, pair)| *pair))
                        .collect();
                    following(&data_root, &pairs, follow.map_or(1, |f| f.every));
                }
                // A pair the screen just added is fetched now; then the wait goes on.
                let added = settings.wait_added(until_next(crate::clock::now_millis(), 1));
                if !added.is_empty() {
                    // The pairs leave the list of those starting when the round is over, in
                    // any way (a panic too).
                    struct Begun<'a>(&'a Settings, Vec<&'static str>);
                    impl Drop for Begun<'_> {
                        fn drop(&mut self) {
                            lock(&self.0.starting).retain(|p| !self.1.contains(p));
                        }
                    }
                    let _begun = Begun(&settings, added.iter().map(|(_, pair)| *pair).collect());
                    let every = settings.get().map_or(1, |f| f.every);
                    let follow = Follow {
                        pairs: added,
                        every,
                    };
                    round(
                        kind,
                        &follow,
                        &|provider, pair| app.follow(kind, provider, pair),
                        &log,
                        &going,
                    );
                    continue;
                }
                // Nothing added: the wait ran out, at the round's second of the minute.
                // Each quarter of an hour, whatever is followed: the days' files of the bars
                // made from the rates that are no longer read are removed (fx_live.rs).
                if kind.market == "FX" && is_round(crate::clock::now_millis(), 15) {
                    app.roll_fx_live();
                }
                let Some(follow) = settings.get() else {
                    continue;
                };
                if !is_round(crate::clock::now_millis(), follow.every) {
                    continue;
                }
                round(
                    kind,
                    &follow,
                    &|provider, pair| app.follow(kind, provider, pair),
                    &log,
                    &going,
                );
            }
        });
    if let Err(error) = spawned {
        eprintln!("qrp service: the rounds of following not started: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_file_names_providers_and_pairs_of_the_table() {
        let follow =
            Follow::parse("# 毎分の取り込み\ngmo-fx USD_JPY\n\ngmo-fx EUR_JPY # 次\n").unwrap();
        assert_eq!(
            follow.pairs,
            vec![
                ("gmo-fx".to_owned(), "USD_JPY"),
                ("gmo-fx".to_owned(), "EUR_JPY")
            ]
        );
        assert_eq!(follow.describe(), "USD_JPY (gmo-fx), EUR_JPY (gmo-fx)");
        assert_eq!(follow.every, 1);
        let slow = Follow::parse("every 15 # 分\ngmo-fx USD_JPY\n").unwrap();
        assert_eq!((slow.every, slow.pairs.len()), (15, 1));
        assert_eq!(slow.describe(), "USD_JPY (gmo-fx), every 15 minutes");
        for bad in [
            "",
            "# nothing\n",
            "gmo-fx",
            "gmo-fx USD_JPY extra",
            "gmo-fx ZAR_JPY",
            "gmo/fx USD_JPY",
            "gmo-fx USD_JPY\ngmo-fx USD_JPY",
            "every 15",
            "every\ngmo-fx USD_JPY",
            "every 7\ngmo-fx USD_JPY",
            "every 0\ngmo-fx USD_JPY",
            "every 15 30\ngmo-fx USD_JPY",
            "every 15\nevery 15\ngmo-fx USD_JPY",
        ] {
            assert!(Follow::parse(bad).is_err(), "{bad:?}");
        }
    }

    /// The crypto symbols' file names its own table, and its lines and refusals are its own.
    #[test]
    fn the_crypto_file_names_symbols_of_its_table_and_its_rounds_log_their_own_event() {
        let follow = Follow::parse_of(&CRYPTO, "every 5\ngmo-coin BTC_JPY\n").unwrap();
        assert_eq!(follow.pairs, vec![("gmo-coin".to_owned(), "BTC_JPY")]);
        assert_eq!(
            Follow::parse_of(&CRYPTO, &follow.text(&CRYPTO)).unwrap(),
            follow
        );
        let refused = Follow::parse_of(&CRYPTO, "gmo-coin USD_JPY").unwrap_err();
        assert!(refused.starts_with("crypto-follow: "), "{refused}");
        assert!(Follow::parse("gmo-coin BTC_JPY").is_err());
        let lines = RefCell::new(Vec::new());
        round(
            &CRYPTO,
            &follow,
            &|provider, symbol| {
                assert_eq!((provider, symbol), ("gmo-coin", "BTC_JPY"));
                (200, json!({"rows": 2, "view": 3, "done": true}))
            },
            &|line| lines.borrow_mut().push(line),
            &|_| {},
        );
        let lines = lines.borrow();
        assert_eq!(
            (&lines[0]["event"], &lines[0]["pair"], &lines[0]["rows"]),
            (&json!("crypto_follow"), &json!("BTC_JPY"), &json!(2))
        );
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::of(&CRYPTO, dir.path().join(CRYPTO.file), None);
        let set = RefCell::new(Vec::new());
        let body = json!({"human_confirmed": true, "every": 5,
            "pairs": [{"provider": "gmo-coin", "pair": "ETH_JPY"}]});
        assert!(
            settings
                .put(&body, &|line| set.borrow_mut().push(line))
                .is_ok()
        );
        assert_eq!(
            set.borrow()[0],
            json!({"event": "crypto_follow_set", "pairs": ["ETH_JPY"], "every": 5})
        );
        assert_eq!(
            settings.wait_added(Duration::ZERO),
            [("gmo-coin".to_owned(), "ETH_JPY")]
        );
    }

    #[test]
    fn the_screen_writes_the_file_and_the_rounds_follow_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fx-follow");
        let settings = Settings::new(file.clone(), None);
        let lines = RefCell::new(Vec::new());
        let log = |line: Value| lines.borrow_mut().push(line);
        let body = |r: Result<Response, Response>| -> (u16, Value) {
            let r = r.unwrap_or_else(|e| e);
            (r.status, serde_json::from_slice(&r.body).unwrap())
        };
        let (_, off) = body(settings.read());
        assert_eq!(
            (&off["on"], &off["every"], &off["pairs"]),
            (&json!(false), &json!(1), &json!([]))
        );
        // Without the person's confirmation nothing is written.
        let asked = json!({"every": 15, "pairs": [{"provider": "gmo-fx", "pair": "USD_JPY"}]});
        let (status, refused) = body(settings.put(&asked, &log));
        assert_eq!(
            (status, &refused["error"]["code"]),
            (400, &json!("HUMAN_CONFIRMATION_REQUIRED"))
        );
        assert!(!file.exists() && settings.get().is_none());
        let confirmed = |every: Value, pairs: Value| json!({"human_confirmed": true, "every": every, "pairs": pairs});
        let (status, on) = body(settings.put(
            &confirmed(
                json!(15),
                json!([{"provider": "gmo-fx", "pair": "USD_JPY"},
                {"provider": "gmo-fx", "pair": "EUR_JPY"}]),
            ),
            &log,
        ));
        assert_eq!(status, 200, "{on}");
        assert_eq!((&on["on"], &on["every"]), (&json!(true), &json!(15)));
        assert_eq!(
            on["pairs"][1],
            json!({"provider": "gmo-fx", "pair": "EUR_JPY", "last": null})
        );
        // The file is what a start of the Service reads, and the rounds follow it at once.
        let written = Follow::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(Some(&written), settings.get().as_ref());
        assert_eq!((written.every, written.pairs.len()), (15, 2));
        assert_eq!(
            lines.borrow()[0],
            json!({"event": "fx_follow_set", "pairs": ["USD_JPY", "EUR_JPY"], "every": 15})
        );
        // A round's line of a pair is read back with it.
        settings
            .noted(&json!({"event": "fx_follow", "pair": "EUR_JPY", "status": 200, "rows": 15}));
        assert_eq!(body(settings.read()).1["pairs"][1]["last"]["rows"], 15);
        for bad in [
            confirmed(json!(7), json!([{"provider": "gmo-fx", "pair": "USD_JPY"}])),
            confirmed(
                json!(15),
                json!([{"provider": "gmo-fx", "pair": "ZAR_JPY"}]),
            ),
            confirmed(
                json!(15),
                json!([{"provider": "gmo fx\nevery 1", "pair": "USD_JPY"}]),
            ),
            confirmed(
                json!(15),
                json!([{"provider": "gmo-fx", "pair": "USD_JPY"},
                {"provider": "gmo-fx", "pair": "USD_JPY"}]),
            ),
            confirmed(json!(15), json!("USD_JPY")),
        ] {
            let (status, refused) = body(settings.put(&bad, &log));
            assert_eq!(
                (status, &refused["error"]["code"]),
                (400, &json!("INVALID_FX_FOLLOW")),
                "{bad}"
            );
        }
        assert_eq!(
            Some(&written),
            settings.get().as_ref(),
            "a refused change changes nothing"
        );
        // No pair: off, and no file for the next start.
        let (status, off) = body(settings.put(&confirmed(Value::Null, json!([])), &log));
        assert_eq!((status, &off["on"]), (200, &json!(false)));
        assert!(!file.exists() && settings.get().is_none());
    }

    #[test]
    fn a_round_is_run_in_the_minutes_that_are_multiples_of_the_interval() {
        let minute = 60_000;
        assert!(is_round(10_000, 1) && is_round(7 * minute + 10_000, 1));
        assert!(is_round(10_000, 15) && is_round(45 * minute + 10_000, 15));
        assert!(!is_round(14 * minute + 59_999, 15) && !is_round(16 * minute, 15));
        assert!(is_round(120 * minute, 60) && !is_round(90 * minute, 60));
        // What the file's text says is what was set.
        let follow = Follow::parse("every 15\ngmo-fx USD_JPY").unwrap();
        assert_eq!(Follow::parse(&follow.text(&FX)).unwrap(), follow);
        let each = Follow::parse("gmo-fx USD_JPY").unwrap();
        assert_eq!(Follow::parse(&each.text(&FX)).unwrap(), each);
    }

    #[test]
    fn the_round_starts_at_its_second_of_each_minute() {
        assert_eq!(until_next(0, 1), Duration::from_secs(10));
        assert_eq!(until_next(9_999, 1), Duration::from_millis(1));
        assert_eq!(until_next(10_000, 1), Duration::from_secs(60));
        assert_eq!(until_next(59_000, 1), Duration::from_secs(11));
        assert_eq!(until_next(120_500, 1), Duration::from_millis(9_500));
        // Every 15 minutes: at :00:10, :15:10, :30:10 and :45:10 of each hour.
        let minute = 60_000;
        assert_eq!(until_next(0, 15), Duration::from_secs(10));
        assert_eq!(until_next(10_000, 15), Duration::from_secs(900));
        assert_eq!(until_next(14 * minute, 15), Duration::from_secs(70));
        assert_eq!(
            until_next(3_600_000 + 31 * minute, 15),
            Duration::from_secs(14 * 60 + 10)
        );
        assert_eq!(
            until_next(59 * minute + 59_000, 60),
            Duration::from_secs(11)
        );
    }

    #[test]
    fn a_round_catches_up_until_done_and_logs_one_line_per_pair() {
        let follow = Follow::parse("gmo-fx USD_JPY\ngmo-fx EUR_JPY").unwrap();
        let asked = RefCell::new(Vec::new());
        let answers = RefCell::new(vec![
            (200, json!({"rows": 1440, "view": 7, "done": false})),
            (200, json!({"rows": 3, "view": 8, "done": true})),
            (409, json!({"error": {"code": "PROVIDER_NOT_READY"}})),
        ]);
        let lines = RefCell::new(Vec::new());
        round(
            &FX,
            &follow,
            &|provider, pair| {
                asked.borrow_mut().push(format!("{provider} {pair}"));
                answers.borrow_mut().remove(0)
            },
            &|line| lines.borrow_mut().push(line),
            &|_| {},
        );
        assert_eq!(
            *asked.borrow(),
            ["gmo-fx USD_JPY", "gmo-fx USD_JPY", "gmo-fx EUR_JPY"]
        );
        let lines = lines.borrow();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["rows"], 1443);
        assert_eq!(lines[0]["view"], 8);
        assert_eq!(lines[0]["batches"], 2);
        assert_eq!(lines[0]["done"], true);
        assert_eq!(lines[0]["through"], Value::Null);
        assert_eq!(lines[1]["status"], 409);
        assert_eq!(lines[1]["code"], "PROVIDER_NOT_READY");
        assert_eq!(lines[1]["done"], false);
    }

    /// A pair the screen adds is handed to the rounds' thread at once (the pairs followed
    /// before are not), and while it is fetched its line so far says how far it reached.
    #[test]
    fn a_pair_added_is_fetched_at_once_and_its_progress_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::new(dir.path().join("fx-follow"), None);
        let pairs = |list: &[&str]| -> Value {
            json!({"human_confirmed": true, "every": 15,
                "pairs": list.iter().map(|p| json!({"provider": "gmo-fx", "pair": p})).collect::<Vec<_>>()})
        };
        assert!(settings.wait_added(Duration::ZERO).is_empty());
        assert!(settings.put(&pairs(&["USD_JPY"]), &|_| {}).is_ok());
        let begun = Instant::now();
        assert_eq!(
            settings.wait_added(Duration::from_secs(60)),
            [("gmo-fx".to_owned(), "USD_JPY")]
        );
        assert!(begun.elapsed() < Duration::from_secs(1));
        // One more pair: only it. A pair taken off: nothing.
        assert!(
            settings
                .put(&pairs(&["USD_JPY", "EUR_JPY"]), &|_| {})
                .is_ok()
        );
        assert_eq!(
            settings.wait_added(Duration::ZERO),
            [("gmo-fx".to_owned(), "EUR_JPY")]
        );
        assert!(settings.put(&pairs(&["EUR_JPY"]), &|_| {}).is_ok());
        assert!(settings.wait_added(Duration::ZERO).is_empty());
        // The line so far after each batch, then the last.
        let follow = Follow::parse("gmo-fx EUR_JPY").unwrap();
        let answers = RefCell::new(vec![
            (
                200,
                json!({"rows": 1440, "view": 7, "done": false, "through": "2023-11-01T00:00:00Z"}),
            ),
            (
                200,
                json!({"rows": 1440, "view": 8, "done": false, "through": "2023-11-06T00:00:00Z"}),
            ),
            (
                200,
                json!({"rows": 3, "view": 9, "done": true, "through": "2026-12-06T04:00:00Z"}),
            ),
        ]);
        round(
            &FX,
            &follow,
            &|_, _| answers.borrow_mut().remove(0),
            &|line| settings.noted(&line),
            &|line| {
                if line["batches"] == 2 {
                    settings.noted(&line);
                }
            },
        );
        let read = |s: &Settings| -> Value {
            let r = s.read().unwrap_or_else(|e| e);
            serde_json::from_slice(&r.body).unwrap()
        };
        let last = &read(&settings)["pairs"][0]["last"];
        assert_eq!(
            (
                &last["done"],
                &last["through"],
                &last["rows"],
                &last["going"]
            ),
            (
                &json!(true),
                &json!("2026-12-06T04:00:00Z"),
                &json!(2883),
                &Value::Null
            )
        );
        let going = RefCell::new(Vec::new());
        let answers = RefCell::new(vec![
            (
                200,
                json!({"rows": 1440, "done": false, "through": "2023-11-01T00:00:00Z"}),
            ),
            (
                200,
                json!({"rows": 3, "done": true, "through": "2026-12-06T04:00:00Z"}),
            ),
        ]);
        round(
            &FX,
            &follow,
            &|_, _| answers.borrow_mut().remove(0),
            &|_| {},
            &|line| going.borrow_mut().push(line),
        );
        let going = going.borrow();
        assert_eq!(going.len(), 1);
        assert_eq!(
            (&going[0]["going"], &going[0]["through"], &going[0]["rows"]),
            (&json!(true), &json!("2023-11-01T00:00:00Z"), &json!(1440))
        );
    }

    #[test]
    fn a_round_stops_a_catch_up_that_never_ends() {
        let follow = Follow::parse("gmo-fx USD_JPY").unwrap();
        let count = RefCell::new(0);
        let lines = RefCell::new(Vec::new());
        round(
            &FX,
            &follow,
            &|_, _| {
                *count.borrow_mut() += 1;
                (200, json!({"rows": 0, "view": null, "done": false}))
            },
            &|line| lines.borrow_mut().push(line),
            &|_| {},
        );
        assert_eq!(*count.borrow(), CATCH_UP);
        assert_eq!(lines.borrow()[0]["done"], false);
    }
}
