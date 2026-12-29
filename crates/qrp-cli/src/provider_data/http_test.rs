//! A daily series taken in through the HTTP entrance of the Service (旧番号 1797, 旧番号 1712): the
//! calls of the screen (`POST /api/providers/<name>/data`) and the questions a person asks
//! of the rows that come to be stored (`POST /api/qql/run`, `series_catalog` and
//! `series_rows`), with the Service's own clock.
//!
//! `story_test.rs` and `story_restart_test.rs` give `fetch` the time of each intake; the
//! hub reads the clock itself (`Hub::data`), and no door lets a caller give it a time (none
//! is added). So the publication times and the times a question is asked at are worked out from the clock
//! at the start of the test, and
//! every instant is told with margins of an hour or more, so that nothing waits for a second
//! to pass: the rows published days ago are the past, the ones published minutes ago are the
//! ordinary intake's, and a question asked "as of an hour ago" sees what the rows of the
//! past say, "as of an hour from now" what the hub has shown since.
//!
//! What is checked, through the entrance only: the first intake (the past, with a row the
//! source does not stamp), the ordinary intake after it (a new period and a correction),
//! a late correction of another period, and then the periods asked again by hand, twice: the
//! same answer comes back and the values and the row counts a person is told stay as they
//! were. The provider is a shell script that answers `data.read` with the file the test
//! writes before each call. Synthetic values only.

use std::fs;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::story_test::{DAY, HOUR, MINUTE, instant_text};
use crate::api::App;
use crate::http::Request;

const SCRIPT: &str = r#"while IFS= read -r l; do
  id=$(printf '%s' "$l" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$l" in
    *'"method":"hello"'*) printf '{"id":%s,"result":{"protocol":"0.1","provider":{"name":"fake","version":"1"},"epoch":"e1","instance":{"id":"i-1","started_at":"2026-11-20T00:00:00Z"}}}\n' "$id";;
    *'"method":"spec"'*) printf '{"id":%s,"result":{"provider":{"name":"fake","version":"1"},"protocol":{"min":"0.1","max":"0.1"},"kind":"external","execution":"API","features":{},"markets":{},"data":{"access":"GRANTED","rate_limit":"1000/s","terms":{"storable":{"value":"CONDITIONAL","conditions":["own research"]}},"datasets":[{"id":"alt.d1","shape":"series","entity":{"kind":"instrument","scheme":"JP_CODE"},"period":{"kind":"date","zone":"Asia/Tokyo","frequency":"P1D"},"fields":[{"name":"visits","type":"decimal","unit":"count"}],"publication":{"stamped":true},"storage":{"sealed":false}}]},"connection":{"always_on":true}}}\n' "$id";;
    *'"method":"data.read"'*) printf '{"id":%s,"result":' "$id"; cat "$1"; printf '}\n';;
    *'"method":"shutdown"'*) printf '{"id":%s,"result":{}}\n' "$id"; exit 0;;
    *) printf '{"id":%s,"result":{}}\n' "$id";;
  esac
done"#;

const RELATION: &str = "fake.alt.d1.v1";
/// The periods of the story, in the zone of the dataset.
const P1: &str = "2026-12-20";
const P2: &str = "2026-12-21";
const P3: &str = "2026-12-22";

struct Entrance {
    app: App,
    dir: tempfile::TempDir,
    /// The microseconds since the epoch at the start of the test.
    start: i64,
}

fn clock() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64
}

impl Entrance {
    fn plan(&self) -> PathBuf {
        self.dir.path().join("plan.json")
    }

    /// `offset` microseconds from the start of the test, as the source writes a time.
    fn at(&self, offset: i64) -> String {
        instant_text(self.start + offset)
    }

    fn call(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let request = Request {
            peer: "127.0.0.1".parse::<IpAddr>().unwrap(),
            method: method.into(),
            path: path.into(),
            query: String::new(),
            host: Some("127.0.0.1:8000".into()),
            origin: None,
            content_type: Some("application/json".into()),
            bearer: None,
            forwarded: false,
            accepts_gzip: false,
            body: body.to_string().into_bytes(),
        };
        let response = self.app.handle(&request);
        let answer = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        (response.status, answer)
    }

    /// One call of the screen to take rows in: what the source says now is `rows` (the file
    /// the provider reads), `extra` is what the call adds (a period asked by hand).
    fn take(&self, rows: Value, extra: Value) -> Value {
        let answer = json!({"rows": rows, "next_cursor": "c", "complete": true});
        fs::write(self.plan(), answer.to_string()).unwrap();
        let mut body = json!({"id": "alt.d1", "fetch": true, "human_confirmed": true,
            "terms_confirmed": true});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        let (status, answer) = self.call("POST", "/api/providers/fake/data", &body);
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["done"], json!(true), "{answer}");
        answer
    }

    fn ask(&self, query: Value) -> Value {
        let (status, answer) = self.call(
            "POST",
            "/api/qql/run",
            &json!({"caller": "screen", "query": query}),
        );
        assert_eq!(status, 200, "{answer}");
        answer
    }

    /// What a person is told of the relation: the rows the catalog counts, and, of the
    /// entity, the rows a question with no `as_of` lists (their total and their number).
    fn told(&self, entity: &str) -> (Value, Value, usize) {
        let catalog = self.ask(json!({"kind": "series_catalog"}));
        let listed = self.ask(json!({"kind": "series_rows", "relation": RELATION,
            "entity": entity, "limit": 5000}));
        (
            catalog["relations"][0]["rows"].clone(),
            listed["total"].clone(),
            listed["rows"].as_array().unwrap().len(),
        )
    }

    /// What the relation shows of `entity` as of `offset` from the start: period to value.
    fn shown(&self, entity: &str, offset: i64) -> Vec<(String, f64)> {
        let answer = self.ask(json!({"kind": "series_rows", "relation": RELATION,
            "entity": entity, "as_of": self.at(offset), "limit": 5000}));
        answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let value = &row["values"]["visits"];
                (
                    row["period"].as_str().unwrap().to_owned(),
                    value
                        .as_f64()
                        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
                        .unwrap(),
                )
            })
            .collect()
    }
}

fn row(entity: &str, period: &str, visits: &str, published: Option<String>) -> Value {
    let mut row = json!({"entity": entity, "period": period, "fields": {"visits": visits}});
    if let Some(published) = published {
        row["published_at"] = json!(published);
    }
    row
}

fn pairs(list: &[(&str, f64)]) -> Vec<(String, f64)> {
    list.iter().map(|(p, v)| ((*p).to_owned(), *v)).collect()
}

/// The entrance, with the provider approved and connected.
fn open() -> Entrance {
    let dir = tempfile::tempdir().unwrap();
    let data_root = dir.path().join("data");
    let place = data_root.join("providers").join("fake");
    fs::create_dir_all(&place).unwrap();
    crate::consent::tests::agree_all(&data_root);
    let plan = dir.path().join("plan.json");
    fs::write(&plan, r#"{"rows":[],"next_cursor":"c","complete":true}"#).unwrap();
    let manifest = json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
        "command": ["sh", "-c", SCRIPT, "fake", plan.to_str().unwrap()],
        "needs": ["a shell"]});
    fs::write(place.join("provider.json"), manifest.to_string()).unwrap();
    let app = App::new(
        "t".into(),
        data_root,
        dir.path().join("web"),
        Arc::new(crate::fetch::Providers::from_env().unwrap()),
        None,
        None,
        Arc::new(crate::features::Previews::new(
            qrp_data::schedule::Scheduler::for_host(),
        )),
        8000,
        Arc::new(crate::notify::Notifier::from_env().unwrap()),
    );
    let entrance = Entrance {
        app,
        dir,
        start: clock(),
    };
    let (_, listed) = entrance.call("GET", "/api/providers", &Value::Null);
    let fingerprint = listed["providers"][0]["fingerprint"].clone();
    let (status, answer) = entrance.call(
        "POST",
        "/api/providers/fake/approve",
        &json!({"fingerprint": fingerprint, "human_confirmed": true}),
    );
    assert_eq!(status, 200, "{answer}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (_, listed) = entrance.call("GET", "/api/providers", &Value::Null);
        if listed["providers"][0]["connection"]["state"] == "READY" {
            break;
        }
        assert!(Instant::now() < deadline, "the provider did not connect");
        std::thread::sleep(Duration::from_millis(10));
    }
    entrance
}

#[test]
fn a_daily_series_taken_in_through_the_entrance_is_shown_as_the_rules_say() {
    let e = open();
    let (a, b, c) = ("7203", "6758", "9984");
    let ago = |offset: i64| Some(e.at(-offset));

    // The first intake is the past: the rows are read from their publication, the one the
    // source does not stamp is stored and held (read from no time).
    let first = e.take(
        json!([
            row(a, P1, "10", ago(5 * DAY)),
            row(a, P2, "11", ago(4 * DAY)),
            row(b, P1, "7", ago(5 * DAY)),
            row(c, P1, "3", None),
        ]),
        json!({}),
    );
    assert_eq!(
        (&first["rows"], &first["held"], &first["ordinary"]),
        (&json!(4), &json!(1), &json!(false)),
        "{first}"
    );
    assert_eq!(e.told(a), (json!(4), json!(2), 2));
    assert_eq!(e.shown(a, HOUR), pairs(&[(P1, 10.0), (P2, 11.0)]));
    assert_eq!(e.shown(b, HOUR), pairs(&[(P1, 7.0)]));
    assert_eq!(
        e.shown(c, HOUR),
        pairs(&[]),
        "a row with no publication is held"
    );

    // The ordinary intake after it: a new period, and a correction of the first one, both
    // published minutes ago. They are read from the instant of the intake, not before it.
    let second = e.take(
        json!([
            row(a, P3, "12", ago(10 * MINUTE)),
            row(a, P1, "10.5", ago(5 * MINUTE)),
        ]),
        json!({}),
    );
    assert_eq!(
        (&second["rows"], &second["held"], &second["ordinary"]),
        (&json!(2), &json!(0), &json!(true)),
        "{second}"
    );
    assert_eq!(e.told(a), (json!(6), json!(4), 4));
    assert_eq!(e.shown(a, -HOUR), pairs(&[(P1, 10.0), (P2, 11.0)]));
    assert_eq!(
        e.shown(a, HOUR),
        pairs(&[(P1, 10.5), (P2, 11.0), (P3, 12.0)])
    );

    // A late correction of another period, again with a publication of minutes ago.
    let third = e.take(json!([row(a, P2, "11.5", ago(MINUTE))]), json!({}));
    assert_eq!(
        (&third["rows"], &third["ordinary"]),
        (&json!(1), &json!(true)),
        "{third}"
    );
    let told = (e.told(a), e.told(b), e.told(c));
    assert_eq!(told.0, (json!(7), json!(5), 5));
    let seen = |offset: i64| (e.shown(a, offset), e.shown(b, offset), e.shown(c, offset));
    let (before, after) = (seen(-HOUR), seen(HOUR));
    assert_eq!(before.0, pairs(&[(P1, 10.0), (P2, 11.0)]));
    assert_eq!(after.0, pairs(&[(P1, 10.5), (P2, 11.5), (P3, 12.0)]));

    // The periods asked again by hand, as the screen does ("read this period again"): the
    // source gives every row it has for them, in the order of the periods and, inside a
    // period, of their publication. A period asked by hand is read from the publication of
    // its rows (data.md 4.23), which for the three rows that came in minutes ago is earlier
    // than the intake that took them: they are added once, and from then on a question as of
    // two minutes before the test began shows them. The stamped rows that are the same as
    // the stored ones are not added, nor the one that is not stamped.
    let history = json!([
        row(a, P1, "10", ago(5 * DAY)),
        row(a, P1, "10.5", ago(5 * MINUTE)),
        row(b, P1, "7", ago(5 * DAY)),
        row(c, P1, "3", None),
        row(a, P2, "11", ago(4 * DAY)),
        row(a, P2, "11.5", ago(MINUTE)),
        row(a, P3, "12", ago(10 * MINUTE)),
    ]);
    let by_hand = json!({"period_from": P1, "period_to": "2026-12-23"});
    let early = |entity| e.shown(entity, -2 * MINUTE);
    assert_eq!(early(a), pairs(&[(P1, 10.0), (P2, 11.0)]));
    let read = e.take(history.clone(), by_hand.clone());
    assert_eq!(
        (&read["rows"], &read["same"]),
        (&json!(3), &json!(4)),
        "{read}"
    );
    assert_eq!(e.told(a), (json!(10), json!(8), 8));
    // (The catalog counts the rows of every entity; the other two entities have one each.)
    assert_eq!(
        (e.told(b), e.told(c)),
        ((json!(10), json!(1), 1), (json!(10), json!(1), 1))
    );
    assert_eq!(early(a), pairs(&[(P1, 10.5), (P2, 11.0), (P3, 12.0)]));
    // What is shown from the intakes on does not change.
    assert_eq!((seen(-HOUR), seen(HOUR)), (before.clone(), after.clone()));

    // Asked again, twice: the same answer comes back, nothing is added, and a person is told
    // the same of the relation as after the first time.
    let settled = (e.told(a), e.told(b), e.told(c), early(a));
    for time in 2..=3 {
        let again = e.take(history.clone(), by_hand.clone());
        assert_eq!(
            (&again["rows"], &again["same"]),
            (&json!(0), &json!(7)),
            "read {time}: {again}"
        );
        assert_eq!(
            (e.told(a), e.told(b), e.told(c), early(a)),
            settled,
            "read {time}"
        );
        assert_eq!(
            (seen(-HOUR), seen(HOUR)),
            (before.clone(), after.clone()),
            "read {time}"
        );
    }
}

/// The daily intake by itself (provider_data_follow.rs) over the same entrance: what it takes
/// in is what the screen's call takes in, once a day, and nothing before a person took the
/// dataset in by hand to the end.
#[test]
fn the_daily_intake_by_itself_takes_in_after_the_first_intake_by_hand_and_adds_nothing_twice() {
    use crate::provider_data_follow::{Follow, Outcome, Schedule, tick};
    let e = open();
    let a = "7203";
    let follow = Follow::parse("fake alt.d1\n").unwrap();
    let call =
        |provider: &str, dataset: &str, fetch: bool| e.app.follow_data(provider, dataset, fetch);
    let log = |_: Value| {};
    // The evening of the day of the test (JST), after the hour of the file.
    let (today, _) = crate::clock::jst_day_hour(crate::clock::now_secs());
    let evening = today.0 as i64 * 86_400 + 20 * 3_600 + 600 - 9 * 3_600;
    let relations = || e.ask(json!({"kind": "series_catalog"}))["relations"].clone();

    // Nothing was taken in by hand: nothing is taken in by itself, and the provider is not
    // asked for a row (the plan only).
    fs::write(
        e.plan(),
        json!({"rows": [row(a, P1, "99", Some(e.at(-MINUTE)))], "next_cursor": "c", "complete": true})
            .to_string(),
    )
    .unwrap();
    let mut schedule = Schedule::default();
    let done = tick(&follow, &mut schedule, evening, &call, &log);
    assert_eq!(done[0].1, Outcome::NotCaughtUp);
    assert_eq!(relations(), json!([]), "nothing is stored");

    // The first intake by hand, to the end; the next day the daily intake takes in the new
    // period and the correction, published minutes ago.
    e.take(
        json!([
            row(a, P1, "10", Some(e.at(-5 * DAY))),
            row(a, P2, "11", Some(e.at(-4 * DAY)))
        ]),
        json!({}),
    );
    assert_eq!(e.told(a), (json!(2), json!(2), 2));
    let next = json!([
        row(a, P3, "12", Some(e.at(-10 * MINUTE))),
        row(a, P1, "10.5", Some(e.at(-5 * MINUTE)))
    ]);
    fs::write(
        e.plan(),
        json!({"rows": next, "next_cursor": "d", "complete": true}).to_string(),
    )
    .unwrap();
    let mut schedule = Schedule::default();
    let done = tick(&follow, &mut schedule, evening + 86_400, &call, &log);
    assert_eq!(
        done[0].1,
        Outcome::Done {
            batches: 1,
            rows: 2
        },
        "{done:?}"
    );
    assert_eq!(e.told(a), (json!(4), json!(4), 4));
    assert_eq!(
        e.shown(a, HOUR),
        pairs(&[(P1, 10.5), (P2, 11.0), (P3, 12.0)])
    );
    // The same day: not again. A Service started again the same day takes it in once more,
    // and the rows it has are not stored twice.
    assert!(
        tick(
            &follow,
            &mut schedule,
            evening + 86_400 + 3_600,
            &call,
            &log
        )
        .is_empty()
    );
    let mut restarted = Schedule::default();
    let done = tick(
        &follow,
        &mut restarted,
        evening + 86_400 + 7_200,
        &call,
        &log,
    );
    assert_eq!(
        done[0].1,
        Outcome::Done {
            batches: 1,
            rows: 0
        },
        "{done:?}"
    );
    assert_eq!(e.told(a), (json!(4), json!(4), 4));
}
