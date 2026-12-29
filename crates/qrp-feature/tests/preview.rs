//! Feature Preview, the selected day's detail and the Preview context over small Data
//! Planes built through `qrp-data` ingestion.

use qrp_data::{DataPlane, Date, View};
use qrp_dsl::ParamValue;
use qrp_feature::{
    FeatureStore, NewVersion, PreviewRequest, Target, compile_saved, context, evidence, preview,
};
use serde_json::{Value, json};
use tempfile::TempDir;

/// A Feature source checked with no saved Feature to call.
fn compile(
    source: &str,
    values: &[(String, qrp_dsl::ParamValue)],
) -> Result<qrp_dsl::Program, qrp_feature::PreviewError> {
    qrp_feature::compile(source, values, &qrp_dsl::expand::NoFeatures).map(|c| c.program)
}

const A: &str = "13010";
const B: &str = "13020";
const C: &str = "13030";

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// Weekday sessions 2024-01-01..=2024-01-19 (15 sessions). A and B are priced and
/// classified every day (sectors 0050 and 0100); C is priced and classified from session 3
/// on with a close too high for a 1,000,000 JPY budget, in sector 0050.
const LEFT: &str = "40010";
const QUIET: &str = "40020";

fn world() -> (TempDir, View, Vec<Date>) {
    world_over("2024-01-01", "2024-01-19")
}

/// [`world`] over the weekdays of `first..=last`.
fn world_over(first: &str, last: &str) -> (TempDir, View, Vec<Date>) {
    world_with(first, last, false)
}

/// [`world_over`], with `leavers` adding one instrument that stops trading and leaves after
/// the third session and one whose last session has a row without prices.
fn world_with(first: &str, last: &str, leavers: bool) -> (TempDir, View, Vec<Date>) {
    let mut calendar = Vec::new();
    let mut d = day(first);
    while d <= day(last) {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let mut bars: Vec<Value> = Vec::new();
    let mut master: Vec<Value> = Vec::new();
    let mut add = |code: &str, k: usize, close: f64, sector: &str| {
        let date = sessions[k].to_string();
        bars.push(
            json!({"Date": date, "Code": code, "O": close, "H": close, "L": close,
                         "C": close, "Vo": 1000.0, "AdjFactor": 1.0}),
        );
        master.push(
            json!({"Date": date, "Code": code, "CoName": format!("会社{code}"),
                           "S33": sector, "S33Nm": format!("業種{sector}"),
                           "Mkt": "0111", "ProdCat": "011"}),
        );
    };
    for k in 0..sessions.len() {
        add(A, k, 100.0 + k as f64, "0050");
        add(B, k, 200.0 - k as f64, "0100");
        if k >= 3 {
            add(C, k, 50_000.0, "0050");
        }
        if leavers && k < 3 {
            add(LEFT, k, 300.0, "0050");
        }
        if leavers && k + 1 < sessions.len() {
            add(QUIET, k, 400.0, "0050");
        }
    }
    if leavers {
        let date = sessions[sessions.len() - 1].to_string();
        bars.push(
            json!({"Date": date, "Code": QUIET, "O": null, "H": null, "L": null,
                         "C": null, "Vo": 0.0, "AdjFactor": 1.0}),
        );
        master.push(
            json!({"Date": date, "Code": QUIET, "CoName": format!("会社{QUIET}"),
                           "S33": "0050", "S33Nm": "業種0050",
                           "Mkt": "0111", "ProdCat": "011"}),
        );
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": rows }).to_string().as_bytes(),
            calendar[0].0,
            calendar[calendar.len() - 1].0,
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    (root, view, sessions)
}

fn id(code: &str) -> String {
    qrp_data::instrument_id(code).unwrap()
}

/// Every file under `root` with its length, to show a Preview writes nothing.
fn tree(root: &std::path::Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                out.push((entry.path().display().to_string(), meta.len()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn instrument_preview_has_values_reasons_warmup_and_the_source_close() {
    let (root, view, s) = world();
    let before = tree(root.path());
    let program = compile(
        "$n:3\ninput primary c: equity_bar\nrolling_mean(c.close, $n)",
        &[],
    )
    .unwrap();
    let out = preview(
        &view,
        &program,
        &PreviewRequest {
            from: s[2],
            to: s[6],
            target: Target::Instrument(id(A)),
        },
    )
    .unwrap();
    assert_eq!(out.range_hint.first_output_day, Some(s[2]));
    assert_eq!(out.range_hint.warmup_observations, 2);
    assert_eq!(out.points.len(), 5);
    assert_eq!(out.points[0].value, Some(101.0));
    assert_eq!(out.points[0].available_time, format!("{}T09:00:00Z", s[2]));
    assert_eq!(out.points[0].admitted, None);
    assert_eq!(
        out.source_close.as_deref().unwrap()[..2],
        [Some(102.0), Some(103.0)]
    );

    // A parameter value changes the window; the warm-up grows with it.
    let program = compile(
        "$n:3\ninput primary c: equity_bar\nrolling_mean(c.close, $n)",
        &[("n".into(), ParamValue::Int(5))],
    )
    .unwrap();
    let out = preview(
        &view,
        &program,
        &PreviewRequest {
            from: s[2],
            to: s[6],
            target: Target::Instrument(id(A)),
        },
    );
    assert_eq!(out.unwrap_err().code, "DSL_INSUFFICIENT_HISTORY");

    // A Feature skips the budget: C has values from its first classified row on, and
    // OUTSIDE_PRIMARY_MEMBERSHIP before it.
    let program = compile("input primary c: equity_bar\nc.close", &[]).unwrap();
    let out = preview(
        &view,
        &program,
        &PreviewRequest {
            from: s[0],
            to: s[4],
            target: Target::Instrument(id(C)),
        },
    )
    .unwrap();
    let values: Vec<Option<f64>> = out.points.iter().map(|p| p.value).collect();
    assert_eq!(values, [None, None, None, Some(50_000.0), Some(50_000.0)]);
    assert!(
        out.points[..3]
            .iter()
            .all(|p| p.reason == Some("OUTSIDE_PRIMARY_MEMBERSHIP"))
    );
    assert_eq!(
        tree(root.path()),
        before,
        "a Preview wrote to the data root"
    );
}

#[test]
fn a_feature_has_values_before_the_unit_rule_period() {
    // The unit rule (rule 3) is a buying rule; a Feature does not apply it.
    let (_root, view, s) = world_over("2023-12-18", "2024-01-05");
    let program = compile("input primary c: equity_bar\nc.close", &[]).unwrap();
    let out = preview(
        &view,
        &program,
        &PreviewRequest {
            from: s[0],
            to: s[s.len() - 1],
            target: Target::Instrument(id(A)),
        },
    )
    .unwrap();
    assert!(s[0] < day("2024-01-01"));
    assert_eq!(out.points.len(), s.len());
    assert!(out.points.iter().all(|p| p.reason.is_none()));
    assert_eq!(out.points[0].value, Some(100.0));
}

#[test]
fn market_and_group_aggregations_return_counts_and_the_day_detail() {
    let (_root, view, s) = world();
    let program = compile("input c: equity_bar\nmean(c.close)", &[]).unwrap();
    let out = preview(
        &view,
        &program,
        &PreviewRequest {
            from: s[2],
            to: s[3],
            target: Target::Market,
        },
    )
    .unwrap();
    assert!(out.source_close.is_none());
    // Without primary the population is every instrument priced that day.
    assert_eq!(out.points[0].value, Some((102.0 + 198.0) / 2.0));
    assert_eq!(
        (out.points[0].admitted, out.points[0].excluded),
        (Some(2), Some(0))
    );
    assert_eq!(out.points[1].admitted, Some(3));

    let detail = evidence(&view, &program, &Target::Market, s[3]).unwrap();
    let members: Vec<&str> = detail
        .members
        .iter()
        .map(|m| m.instrument_id.as_str())
        .collect();
    assert_eq!(members, [id(A), id(B), id(C)]);
    assert_eq!(detail.members[1].group_key.as_deref(), Some("0100"));
    assert_eq!((detail.admitted, detail.excluded), (Some(3), Some(0)));

    // With primary, C is a member although it is over any budget a Strategy would use.
    let program = compile(
        "input primary c: equity_bar\ninput s: sector33\ngroup_mean(c.close, s)",
        &[],
    )
    .unwrap();
    let detail = evidence(&view, &program, &Target::Group("0050".into()), s[3]).unwrap();
    let members: Vec<&str> = detail
        .members
        .iter()
        .map(|m| m.instrument_id.as_str())
        .collect();
    assert_eq!(members, [id(A), id(C)]);
    assert_eq!(detail.value, Some((103.0 + 50_000.0) / 2.0));
    assert_eq!((detail.admitted, detail.excluded), (Some(2), Some(0)));

    // A day that is not a session has no detail; the target must match the output scope.
    assert_eq!(
        evidence(
            &view,
            &program,
            &Target::Group("0050".into()),
            day("2024-01-06")
        )
        .unwrap_err()
        .code,
        "NOT_A_SESSION"
    );
    assert_eq!(
        preview(
            &view,
            &program,
            &PreviewRequest {
                from: s[2],
                to: s[3],
                target: Target::Market,
            },
        )
        .unwrap_err()
        .code,
        "DSL_OUTPUT_SCOPE_MISMATCH"
    );
}

#[test]
fn context_lists_targets_and_the_first_qualified_instrument() {
    let (_root, view, s) = world();
    let ctx = context(&view);
    assert_eq!(ctx.sessions, s);
    assert_eq!((ctx.first, ctx.last), (Some(s[0]), Some(s[s.len() - 1])));
    assert_eq!(ctx.instruments.len(), 3);
    assert_eq!(ctx.instruments[0].name.as_deref(), Some("会社13010"));
    assert!(ctx.instruments.iter().all(|i| i.stock));
    assert_eq!(ctx.groups.len(), 2);
    assert_eq!(ctx.groups[0].key, "0050");
    assert_eq!(ctx.groups[0].name.as_deref(), Some("業種0050"));
    assert_eq!(ctx.default_instrument, Some(id(A)));
}

/// An instrument renamed and moved to a renamed sector keeps its latest name and code, and
/// the sector is listed under the latest name it was given (the rows that repeat one before
/// them add nothing).
#[test]
fn context_takes_the_latest_name_of_an_instrument_and_of_a_sector() {
    let mut calendar = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-01-12") {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let mut bars: Vec<Value> = Vec::new();
    let mut master: Vec<Value> = Vec::new();
    for (k, date) in sessions.iter().enumerate() {
        let date = date.to_string();
        // A is renamed at the fourth session and its sector is renamed with it; B stays.
        let (name, sector_name) = if k < 3 {
            ("旧社名", "旧業種")
        } else {
            ("新社名", "新業種")
        };
        for (code, name, sector, sector_name) in [
            (A, name, "0050", sector_name),
            (B, "会社B", "0100", "業種B"),
        ] {
            bars.push(
                json!({"Date": date, "Code": code, "O": 100.0, "H": 100.0, "L": 100.0,
                       "C": 100.0, "Vo": 1000.0, "AdjFactor": 1.0}),
            );
            master.push(json!({"Date": date, "Code": code, "CoName": name,
                       "S33": sector, "S33Nm": sector_name,
                       "Mkt": "0111", "ProdCat": "011"}));
        }
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": rows }).to_string().as_bytes(),
            calendar[0].0,
            calendar[calendar.len() - 1].0,
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();

    let ctx = context(&view);
    let of = |code: &str| {
        ctx.instruments
            .iter()
            .find(|i| i.instrument_id == id(code))
            .unwrap()
    };
    assert_eq!(of(A).name.as_deref(), Some("新社名"));
    assert_eq!(
        of(A).code.as_deref(),
        Some("130100"[..5].to_owned().as_str())
    );
    assert_eq!(of(B).name.as_deref(), Some("会社B"));
    let groups: Vec<(&str, Option<&str>)> = ctx
        .groups
        .iter()
        .map(|g| (g.key.as_str(), g.name.as_deref()))
        .collect();
    assert_eq!(groups, [("0050", Some("新業種")), ("0100", Some("業種B"))]);
}

#[test]
fn context_tells_what_has_left_the_market_from_a_day_without_a_trade() {
    let (_root, view, _) = world_with("2024-01-01", "2024-01-19", true);
    let listed = |code: &str| {
        context(&view)
            .instruments
            .iter()
            .find(|i| i.instrument_id == id(code))
            .unwrap()
            .listed_at_last
    };
    assert!(listed(A));
    assert!(listed(QUIET));
    assert!(!listed(LEFT));
}

#[test]
fn a_saved_version_that_no_longer_checks_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = FeatureStore::new(dir.path());
    let saved = store
        .save(
            None,
            &NewVersion {
                name: "x",
                description: "",
                purpose: "",
                source: "input primary c: equity_bar\nno_such_function(c.close)",
                digest: "",
                saved_at: "2026-10-20T00:00:00Z",
            },
        )
        .unwrap();
    assert_eq!(
        compile_saved(&saved, &[], &qrp_dsl::expand::NoFeatures)
            .err()
            .unwrap()
            .code,
        "FEATURE_DEFINITION_INVALID"
    );
}

/// A Preview with the derived store (docs/spec/data.md §4.8) is the Preview without it: an
/// instrument's RSI and the market's mean, over the last day only (the RSI resumed from the
/// `wilder_mean` states stored at the month's first session, its `rolling_mean` reading its
/// window again; the mean has no stored state) and over longer periods. Points are
/// compared by their bits.
#[test]
fn a_preview_with_the_derived_store_is_the_preview_without_it() {
    let (root, view, s) = world_over("2024-01-01", "2024-05-31");
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let rsi = compile(
        &format!(
            "$Day:2\ninput primary c: equity_bar\nrolling_mean(100*wilder_mean(c.close,$Day,{start}),3)"
        ),
        &[],
    )
    .unwrap();
    let market = compile(
        "input primary c: equity_bar\nmean(pct_change(c.close, 5))",
        &[],
    )
    .unwrap();
    let items = [
        qrp_dsl::derived::Item {
            name: "rsi".into(),
            programs: vec![&rsi],
        },
        qrp_dsl::derived::Item {
            name: "market".into(),
            programs: vec![&market],
        },
    ];
    let report = qrp_dsl::derived::update(
        &view,
        &items,
        &qrp_dsl::derived::Options {
            now: 1_800_000_000,
            free_bytes: u64::MAX,
            min_free_bytes: 0,
        },
    )
    .unwrap();
    let outcomes: Vec<&str> = report.items.iter().map(|i| i.outcome.as_str()).collect();
    assert_eq!(outcomes, ["BUILT", "NO_STATE"], "{report:?}");
    let mut without = DataPlane::new(root.path()).open_view().unwrap();
    without.set_derived_root(None);
    let bits = |p: &qrp_feature::Preview| {
        p.points
            .iter()
            .map(|point| {
                (
                    point.day,
                    point.value.map(f64::to_bits),
                    point.reason,
                    point.admitted,
                    point.excluded,
                )
            })
            .collect::<Vec<_>>()
    };
    let n = s.len();
    for (from, to) in [
        (s[n - 1], s[n - 1]),
        (s[n - 3], s[n - 1]),
        (s[10], s[n - 1]),
        (s[30], s[60]),
    ] {
        for (program, target) in [(&rsi, Target::Instrument(id(A))), (&market, Target::Market)] {
            let request = PreviewRequest {
                from,
                to,
                target: target.clone(),
            };
            let with = preview(&view, program, &request).unwrap();
            let expected = preview(&without, program, &request).unwrap();
            assert_eq!(bits(&with), bits(&expected), "{from}..{to} {target:?}");
            assert_eq!(
                format!("{with:?}"),
                format!("{expected:?}"),
                "{from}..{to} {target:?}"
            );
        }
    }
    // The last day alone resumes from the stored states at the month's first session.
    let evaluation = qrp_dsl::evaluate(
        &rsi,
        &view,
        &qrp_dsl::Request {
            from: s[n - 1],
            to: s[n - 1],
            targets: qrp_dsl::Targets::Instruments(vec![id(A)]),
            primary_admission: true,
        },
        |_| {},
    )
    .unwrap();
    let month = s
        .iter()
        .rposition(|d| d.month() != s[n - 1].month())
        .unwrap();
    assert_eq!(evaluation.resumed_after, Some(s[month]));
}
