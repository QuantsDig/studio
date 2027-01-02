//! The public demo's fence (docs/spec/runtime.md §1.6.3, 旧Issue 1555, 旧番号 1504).
//!
//! `<home>/public-demo` (an empty file, or one of comments) makes the Service a demo that
//! anyone on the internet may open (a container behind a cloud front, 旧番号 1554): it listens on
//! every interface, answers every peer, and turns the made-up currency pair `DIG/JPY` on
//! at its start. There is no login, so what keeps a visitor away from credentials, money
//! and the data root is this table: **a call is served only when [`allows`] lists it**.
//! A route added to the Service later is refused here until it is listed, the way the home
//! LAN's table works (lan.rs), and unlike a table of what is refused, which a new route
//! would slip through.
//!
//! The table lists reading what the currency screen shows (the made-up pair's bars, shapes,
//! live rates and slippage), a script checked without saving it, and a trial of the currency
//! rules (`fx_trial`, kept nowhere). **It lists no write**: the demo has no login and one
//! place for every visitor, so a Strategy saved, a Strategy deleted and a Strategy bound to a
//! pair would be seen and changed by every other visitor. A visitor's rules live in the page
//! and are tried without being kept; what is saved is shown to nobody else because nothing
//! is saved. Everything else (credentials, settings, data fetch, accounts, providers, orders
//! and marks, the rates written down, the AI, the stock screens and their Paper Tradings)
//! is refused with `PUBLIC_DEMO_NOT_ALLOWED`.
//!
//! The limit, which keeps one visitor from using up what the others share: a trial takes a
//! place of [`TRIALS_IN_FLIGHT`] (a visitor past it is told the demo is busy at once, not
//! queued), and a body is at most 64 KiB (http.rs). The number is a **default**, not
//! measured on the container's size yet (known-limits R62).

use serde_json::Value;

use crate::remote::Gate;

/// The most trials that run or wait at the same time. One more is refused with
/// `PUBLIC_DEMO_BUSY`. (The work is run by the Service's own scheduler, which runs three
/// heavy jobs at a time, so the places past three are waiting for it.)
pub const TRIALS_IN_FLIGHT: usize = 6;

/// Seconds a call is told to wait (`Retry-After`) while the demo's history is not in yet.
pub const STARTING_RETRY_S: u32 = 2;

/// What a reader that gets a 503 "not ready yet" is told to do, in words: the stdio MCP drops
/// the HTTP headers, so a `Retry-After` never reaches an AI, and the sentence must carry the
/// seconds itself. It is not an empty result nor a success; the same query again, a few times,
/// one at a time; and, if it goes on, the person is told (dot, 12-28).
pub(crate) fn not_ready_ja(seconds: u32) -> String {
    format!(
        "これは0件でも成功でもなく、準備中です。{seconds}秒ほどあけて、同じ問い合わせを1つずつ、数回までやり直してください。それでも続くなら、履歴を取り込み中だと人に伝えてください。"
    )
}

/// [`not_ready_ja`] in English.
pub(crate) fn not_ready_en(seconds: u32) -> String {
    format!(
        "This is neither an empty result nor a success: the data is not ready yet. Wait about {seconds} seconds and send the same query again, one at a time, a few times at most. If it still comes back, tell the person that the history is still being taken in."
    )
}

/// What the public demo may call under `/api/`: `METHOD path` with `_` for one segment of
/// any text. **Default: refused**; a call that is not here does not reach the Service's
/// routes.
const ROUTES: &[(&str, &str)] = &[
    // What the screens ask for before anything else, and the texts they show.
    ("GET", "health"),
    // Asked by `quantsdig start` of its own Service; served to this machine alone
    // ([`machine_only`]).
    ("GET", "alive"),
    ("GET", "rules"),
    ("GET", "consent"),
    ("GET", "setup"),
    ("GET", "handbook"),
    ("GET", "handbook/search"),
    // The currency screen: what is read, as on the LAN's table (lan.rs).
    ("GET", "fx/pairs"),
    ("GET", "fx/bars/_/_/_/_"),
    ("GET", "fx/shapes/_/_"),
    ("GET", "fx/watch"),
    ("GET", "fx/slippage/_/_/_"),
    ("GET", "fx/ticker"),
    ("GET", "fx/live/_"),
    ("GET", "fx/live/_/compare/_"),
    ("GET", "fx/stream"),
    ("GET", "fx/ticks/bars/_/_/_/_"),
    ("GET", "fx/ticks/held/_"),
    // The editor's Help (the functions and the data a formula can name), which the screen of a
    // new Strategy reads.
    ("GET", "features/help"),
    // The Features and the parts: the lists, the days the invented stocks cover, a formula
    // checked without saving it, and a formula tried over the invented stocks (kept nowhere;
    // the Features the dist carries are saved at the start, and a visitor saves none).
    ("GET", "features"),
    ("GET", "features/context"),
    ("POST", "features/analyze"),
    ("POST", "features/preview"),
    ("POST", "features/preview/evidence"),
    ("GET", "parts"),
    ("POST", "parts/analyze"),
    // The Strategies: the list, and a script checked without saving it.
    ("GET", "strategies"),
    ("POST", "strategies/analyze"),
    // A trial of the currency rules. The body is checked by [`run_refusal`].
    ("POST", "qql/run"),
];

/// The writes of the Service that the demo refuses with a reason of their own (they are not in
/// [`ROUTES`] like everything else that is not listed): what a visitor may think of trying,
/// since the home Service takes them.
const KEPT_TO_NOBODY: &[(&str, &str)] = &[
    ("POST", "strategies"),
    ("POST", "strategies/_/delete"),
    ("POST", "features"),
    ("POST", "features/_/versions/_/hide"),
    ("POST", "parts"),
    ("POST", "parts/_/versions/_/hide"),
    ("PUT", "fx/watch/_/_"),
];

/// Why a call that is not served is not: the demo keeps nothing of a visitor's, or it is a
/// call the demo does not have.
pub fn refusal(method: &str, segments: &[&str]) -> &'static str {
    if KEPT_TO_NOBODY
        .iter()
        .any(|(m, pattern)| *m == method && matches(pattern, segments))
    {
        "この公開デモでは、Strategy・分析指標・部品の保存や非表示、見張りの結び付けはできません（来た人みんなで1つの置き場を共有するため、保存すると他の人に見えてしまいます）。式は保存せず、画面の試算で試せます。保存や結び付けは、QuantsDig を自分の機械で動かすと使えます"
    } else {
        "この公開デモで呼べるのは、為替の画面が読むもの・為替の試算・分析指標と部品を読んで試すものだけです。それ以外は、QuantsDig を自分の機械で動かすと使えます"
    }
}

fn matches(pattern: &str, segments: &[&str]) -> bool {
    let mut parts = pattern.split('/');
    for segment in segments {
        match parts.next() {
            Some("_") if !segment.is_empty() => {}
            Some(part) if part == *segment => {}
            _ => return false,
        }
    }
    parts.next().is_none()
}

/// Whether the public demo may serve `method` on `/api/<segments>`.
pub fn allows(method: &str, segments: &[&str]) -> bool {
    ROUTES
        .iter()
        .any(|(m, pattern)| *m == method && matches(pattern, segments))
}

/// Whether a call is answered to this machine alone (a peer on loopback): `start`'s question
/// whether the build it started answers. A visitor is refused it.
pub fn machine_only(method: &str, segments: &[&str]) -> bool {
    matches!((method, segments), ("GET", ["alive"]))
}

/// Whether a call is answered while the demo's history is not in yet: what asks only whether
/// this build answers.
pub fn answers_while_starting(method: &str, segments: &[&str]) -> bool {
    machine_only(method, segments)
}

/// Whether a call computes a trial (and so takes a place of [`TRIALS_IN_FLIGHT`]): a trial of
/// the currency rules, or a formula tried over the invented stocks.
pub fn is_trial(method: &str, segments: &[&str]) -> bool {
    matches!(
        (method, segments),
        (
            "POST",
            ["qql", "run"] | ["features", "preview"] | ["features", "preview", "evidence"]
        )
    )
}

/// Why the body of a trial is not served: only a `POST /api/qql/run` is checked ([`run_refusal`]);
/// a formula's trial is the same call as the home's, over the demo's own stocks.
pub fn trial_refusal(segments: &[&str], body: &Value) -> Option<&'static str> {
    match segments {
        ["qql", "run"] => run_refusal(body),
        _ => None,
    }
}

/// Why the body of a `POST /api/qql/run` is not served: the demo runs a trial of the currency
/// rules (`fx_trial`) and nothing else (the stock demo is not here, and a streamed answer
/// holds a connection for the whole sweep). A query that is wrong in another way is answered
/// by the Service as it always is.
pub fn run_refusal(body: &Value) -> Option<&'static str> {
    if body["query"]["kind"] != "fx_trial" {
        return Some("この公開デモで流せる QQL は為替の試算（kind: fx_trial）だけです");
    }
    if body["stream"] == Value::Bool(true) {
        return Some("この公開デモの試算は stream を付けられません");
    }
    None
}

/// The public demo's state: the places of the trials.
pub struct PublicDemo {
    trials: Gate,
}

impl PublicDemo {
    /// Reads `public-demo`: empty, or only comments and blank lines. Anything else is refused,
    /// so a line written for a later meaning is never taken for "on".
    pub fn parse(text: &str) -> Result<PublicDemo, String> {
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if !line.is_empty() {
                return Err(format!(
                    "public-demo must be empty (or comments only); it has {line:?}"
                ));
            }
        }
        Ok(PublicDemo::with_limits(TRIALS_IN_FLIGHT))
    }

    pub(crate) fn with_limits(trials: usize) -> PublicDemo {
        PublicDemo {
            trials: Gate::limited(trials),
        }
    }

    /// A place for a trial, or none when the demo is busy.
    pub fn trial(&self) -> Option<crate::remote::Place<'_>> {
        self.trials.enter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn segments(path: &str) -> Vec<&str> {
        path.split('/').collect()
    }

    /// The table, turned over: each of its calls is served, with one text for each `_`; and
    /// from each, a call with another method, one more or one fewer segment, or an empty
    /// segment where a text goes, is not.
    #[test]
    fn every_listed_call_is_served_and_its_neighbours_are_not() {
        for (method, pattern) in ROUTES {
            let path: Vec<String> = pattern
                .split('/')
                .enumerate()
                .map(|(n, p)| if p == "_" { format!("x{n}") } else { p.into() })
                .collect();
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            assert!(allows(method, &path), "{method} {pattern}");
            for other in ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD"] {
                if !ROUTES.iter().any(|(m, p)| *m == other && matches(p, &path)) {
                    assert!(!allows(other, &path), "{other} {pattern}");
                }
            }
            let mut longer = path.clone();
            longer.push("more");
            if !ROUTES
                .iter()
                .any(|(m, p)| m == method && matches(p, &longer))
            {
                assert!(!allows(method, &longer), "{method} {pattern} + a segment");
            }
            let shorter = &path[..path.len() - 1];
            if !ROUTES
                .iter()
                .any(|(m, p)| m == method && matches(p, shorter))
            {
                assert!(!allows(method, shorter), "{method} {pattern} - a segment");
            }
            for (n, p) in pattern.split('/').enumerate() {
                if p == "_" {
                    let mut empty = path.clone();
                    empty[n] = "";
                    assert!(!allows(method, &empty), "{method} {pattern}: empty {n}");
                }
            }
        }
    }

    /// Every route of the Service's own table that the demo does not list is refused: the
    /// credentials, the settings, the data fetch, the accounts and providers, the orders and
    /// marks, the rates written down, the AI, and what the stock screens call.
    #[test]
    fn what_is_not_listed_is_refused() {
        for (method, path) in [
            ("POST", "strategies"),
            ("POST", "strategies/s1/delete"),
            ("PUT", "fx/watch/XTS_JPY/s1"),
            ("POST", "alive"),
            ("POST", "consent"),
            ("GET", "lot-sizes"),
            ("POST", "lot-sizes"),
            ("GET", "mcp"),
            ("POST", "earnings-calendar"),
            ("PUT", "setup/credentials/jquants"),
            ("PUT", "setup/jquants/rate-limit"),
            ("POST", "setup/jquants/check"),
            ("PUT", "setup/jquants/daily"),
            ("PUT", "setup/settings"),
            ("POST", "setup/demo/finish"),
            ("POST", "setup/upgrade"),
            ("POST", "setup/plans"),
            ("POST", "setup/plans/p1/confirm"),
            ("POST", "setup/tasks/1/cancel"),
            ("POST", "setup/tasks/1/resume"),
            ("POST", "fx/synthetic"),
            ("GET", "bench"),
            ("POST", "bench"),
            ("POST", "bench/accel"),
            ("POST", "bench/accel/stop"),
            ("GET", "bench/outgoing"),
            ("POST", "bench/send"),
            ("POST", "bench/withdraw"),
            ("POST", "bench/forget"),
            ("POST", "features"),
            ("GET", "features/f1"),
            ("POST", "features/f1/versions/1/hide"),
            ("POST", "parts"),
            ("GET", "parts/p1"),
            ("POST", "parts/p1/versions/1/hide"),
            ("POST", "strategies/runspec"),
            ("POST", "strategies/data-check"),
            ("POST", "strategies/preview"),
            ("POST", "strategies/preview/details"),
            ("POST", "strategies/today"),
            ("POST", "strategies/instruments/search"),
            ("POST", "strategies/s1/hide"),
            ("DELETE", "strategies/s1"),
            ("GET", "fx/follow"),
            ("PUT", "fx/follow"),
            ("GET", "fx/ticks/capture"),
            ("PUT", "fx/ticks/capture"),
            ("GET", "crypto/ticks/capture"),
            ("PUT", "crypto/ticks/capture"),
            ("GET", "fx/ticks/drift/USD_JPY/1/2"),
            ("GET", "fx/auto"),
            ("PUT", "fx/auto"),
            ("GET", "fx/auto/outcomes"),
            ("GET", "fx/orders"),
            ("POST", "fx/orders"),
            ("GET", "fx/ledger"),
            ("POST", "fx/ledger/restart"),
            ("POST", "fx/ledger/checked"),
            ("POST", "fx/orders/checked"),
            ("GET", "fx/positions"),
            ("POST", "fx/positions"),
            ("GET", "fx/book"),
            ("PUT", "fx/watch/USD_JPY/s1/auto"),
            ("POST", "fx/log"),
            ("GET", "fx/daily/x"),
            ("PUT", "fx/daily/x"),
            ("GET", "crypto/symbols"),
            ("GET", "crypto/live/BTC_JPY"),
            ("GET", "crypto/shapes/BTC_JPY/m15"),
            ("GET", "qql/history"),
            ("GET", "qql/results/r1"),
            ("GET", "qql/runs/r1"),
            ("GET", "qql/runs/r1/fx_day/2024-03-18"),
            ("POST", "qql/window"),
            ("GET", "qql/run"),
            ("POST", "qql/jobs/7/cancel"),
            // A sweep of more runs than the synchronous query takes is not for a visitor.
            ("POST", "qql/sweeps"),
            ("GET", "qql/sweeps"),
            ("GET", "qql/sweeps/1"),
            ("GET", "qql/sweeps/1/rows"),
            ("POST", "qql/sweeps/1/cancel"),
            ("POST", "qql/sweeps/1/resume"),
            ("GET", "live-report"),
            ("GET", "reports/latest"),
            ("GET", "notify"),
            ("PUT", "notify/line"),
            ("POST", "notify/test"),
            ("GET", "earlier-homes"),
            ("GET", "updates"),
            ("PUT", "updates/settings"),
            ("POST", "updates/check"),
            ("GET", "providers"),
            ("POST", "providers/rescan"),
            ("POST", "providers/p1/approve"),
            ("POST", "providers/p1/read"),
            ("GET", "accounts"),
            ("POST", "accounts"),
            ("POST", "accounts/a1/check"),
            ("GET", "practices"),
            ("POST", "practices"),
            ("GET", "operations"),
            ("POST", "operations"),
            ("POST", "operations/o1/stop"),
            ("GET", "tradings"),
            ("POST", "tradings"),
            ("POST", "tradings/t1/stop"),
            ("POST", "agent"),
            ("GET", ""),
        ] {
            assert!(!allows(method, &segments(path)), "{method} {path}");
        }
    }

    /// Nothing a visitor keeps is served: a save, a delete and a binding are refused, each with
    /// the reason of its own, and the other refusals with the general one.
    #[test]
    fn what_a_visitor_would_keep_is_refused_with_its_reason() {
        for (method, path) in [
            ("POST", "strategies"),
            ("POST", "strategies/s1/delete"),
            ("PUT", "fx/watch/XTS_JPY/s1"),
            ("POST", "features"),
            ("POST", "features/f1/versions/1/hide"),
            ("POST", "parts"),
            ("POST", "parts/p1/versions/1/hide"),
        ] {
            let segments = segments(path);
            assert!(!allows(method, &segments), "{method} {path}");
            assert!(
                refusal(method, &segments).contains("保存"),
                "{method} {path}"
            );
        }
        // What the table lists never keeps anything: only a read, a formula or script checked,
        // a trial.
        for (method, pattern) in ROUTES {
            assert!(
                *method == "GET"
                    || [
                        "strategies/analyze",
                        "qql/run",
                        "features/analyze",
                        "features/preview",
                        "features/preview/evidence",
                        "parts/analyze",
                    ]
                    .contains(pattern),
                "{method} {pattern}"
            );
        }
        // The formulas tried over the invented stocks take a place like a currency trial, and
        // only a QQL body is held to the currency trial.
        assert!(is_trial("POST", &segments("features/preview")));
        assert!(is_trial("POST", &segments("features/preview/evidence")));
        assert!(!is_trial("POST", &segments("features/analyze")));
        let search = json!({"query": {"kind": "search"}});
        assert!(trial_refusal(&segments("qql/run"), &search).is_some());
        assert!(trial_refusal(&segments("features/preview"), &search).is_none());
        assert!(!refusal("POST", &segments("accounts")).contains("保存"));
        assert!(is_trial("POST", &segments("qql/run")));
        assert!(!is_trial("GET", &segments("qql/run")));
    }

    #[test]
    fn a_trial_of_the_currency_rules_is_the_only_query() {
        assert_eq!(
            run_refusal(&json!({"query": {"kind": "fx_trial", "asset": "x"}})),
            None
        );
        assert_eq!(
            run_refusal(&json!({"query": {"kind": "fx_trial"}, "explain": true})),
            None
        );
        for body in [
            json!({}),
            json!({"query": {"kind": "instruments"}}),
            json!({"query": {"kind": "fx_trial_vary"}}),
            // Nor a sweep of the made-up pair's values, which the app runs (旧Issue 1811).
            json!({"query": {"kind": "fx_trial_vary", "asset": "synth.fx.xtsjpy.m1"}, "stream": true}),
            json!({"query": {"kind": ["fx_trial"]}}),
            json!({"query": "fx_trial"}),
            json!({"query": {"kind": "fx_trial"}, "stream": true}),
        ] {
            assert!(run_refusal(&body).is_some(), "{body}");
        }
    }

    #[test]
    fn the_file_is_empty_or_comments() {
        for ok in ["", "\n", "# a demo for anyone\n\n  # more\n"] {
            assert!(PublicDemo::parse(ok).is_ok(), "{ok:?}");
        }
        for bad in ["on", "# x\nlimit 3\n", "8000"] {
            let refused = PublicDemo::parse(bad).err().unwrap();
            assert!(
                refused.starts_with("public-demo must be empty"),
                "{refused}"
            );
        }
    }

    #[test]
    fn trials_past_the_limit_are_refused_at_once_and_a_place_comes_back() {
        let demo = PublicDemo::with_limits(2);
        let first = demo.trial().unwrap();
        let second = demo.trial().unwrap();
        assert!(demo.trial().is_none());
        drop(first);
        let third = demo.trial().unwrap();
        assert!(demo.trial().is_none());
        drop((second, third));
        assert!(demo.trial().is_some());
    }
}
