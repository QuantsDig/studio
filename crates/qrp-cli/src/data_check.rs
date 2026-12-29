//! What a Strategy's text reads of the data, beside what the Data Lake holds and what each
//! J-Quants plan provides: `POST /api/strategies/data-check` (docs/spec/strategy.md §6).
//!
//! It states facts and refuses nothing: saving, analysing and running do not ask it, and it
//! carries no verdict, label or threshold. A source is listed with the fields the Strategy
//! reads from it, the rows and dates the Lake holds, the days of the asked period the Lake does
//! not hold, and per plan whether the plan provides the source and the days it reaches.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use qrp_data::{Date, RelationCoverage};
use qrp_dsl::Reads;
use qrp_strategy::Strategy;
use serde_json::{Value, json};

use crate::clock;
use crate::features;
use crate::http::Response;
use crate::strategies::{bad, preview_definition};

type Answer = Result<Response, Response>;

/// The J-Quants plans as the data-spec page lists them (https://jpx-jquants.com/ja/spec/data-spec,
/// read 2026-11-19): the years the plan reaches back and the weeks its data lags. The page
/// words the Free range as "12週間前〜2年12週間前まで": the window ends 12 weeks before today and
/// starts 2 years before that. The plan's actual days are the ones the API answers with
/// (`Your subscription covers the following dates`), which the fetch task reads; this table is
/// for telling a person before they have the plan.
const PLANS: [Plan; 4] = [
    Plan {
        name: "Free",
        years: 2,
        delay_weeks: 12,
    },
    Plan {
        name: "Light",
        years: 5,
        delay_weeks: 0,
    },
    Plan {
        name: "Standard",
        years: 10,
        delay_weeks: 0,
    },
    Plan {
        name: "Premium",
        years: 20,
        delay_weeks: 0,
    },
];

struct Plan {
    name: &'static str,
    years: i32,
    delay_weeks: i32,
}

/// Where the snapshot of the plan table comes from.
const PLAN_TABLE_SOURCE: &str = "https://jpx-jquants.com/ja/spec/data-spec";
const PLAN_TABLE_CHECKED_ON: &str = "2026-11-19";

/// A place the data comes from.
struct Source {
    id: &'static str,
    provider: &'static str,
    /// The Data Plane relation it is stored in.
    relation: &'static str,
    /// The first plan (an index of [`PLANS`]) that provides it; `None` for a source that is no
    /// J-Quants plan's (the Bank of Japan's rate).
    from_plan: Option<usize>,
    /// Whether a row is read on the days after it too, until the next one (the row in effect,
    /// the row published last): the days after the Lake's last row are then not days it lacks.
    as_of: bool,
}

const BARS: Source = Source {
    id: "equities/bars/daily",
    provider: "J-Quants",
    relation: "daily_market",
    from_plan: Some(0),
    as_of: false,
};
const CALENDAR: Source = Source {
    id: "markets/calendar",
    provider: "J-Quants",
    relation: "calendar",
    from_plan: Some(0),
    as_of: false,
};
const MASTER: Source = Source {
    id: "equities/master",
    provider: "J-Quants",
    relation: "classification",
    from_plan: Some(0),
    as_of: true,
};
const VALUATION: Source = Source {
    id: "equities/valuation",
    provider: "J-Quants",
    relation: "daily_valuation",
    from_plan: Some(0),
    as_of: false,
};
const SUMMARY: Source = Source {
    id: "fins/summary",
    provider: "J-Quants",
    relation: "fins",
    from_plan: Some(0),
    as_of: true,
};
const EARNINGS_DATE: Source = Source {
    id: "fins/earnings-date",
    provider: "J-Quants",
    relation: "fins",
    from_plan: Some(0),
    as_of: true,
};
const USDJPY: Source = Source {
    id: "boj/FM08/FXERD04",
    provider: "日本銀行",
    relation: "fx_usdjpy",
    from_plan: None,
    as_of: false,
};

/// Standard and above (an index of [`PLANS`]).
const STANDARD: Option<usize> = Some(2);
const TOPIX: Source = Source {
    id: "indices/bars/daily/topix",
    provider: "J-Quants",
    relation: "index_topix",
    // Light and above.
    from_plan: Some(1),
    as_of: false,
};
const INDEX_BARS: Source = Source {
    id: "indices/bars/daily",
    provider: "J-Quants",
    relation: "index_bars",
    from_plan: STANDARD,
    as_of: false,
};
const MARGIN_INTEREST: Source = Source {
    id: "markets/margin-interest",
    provider: "J-Quants",
    relation: "margin_interest",
    from_plan: STANDARD,
    as_of: true,
};
const MARGIN_ALERT: Source = Source {
    id: "markets/margin-alert",
    provider: "J-Quants",
    relation: "margin_alert",
    from_plan: STANDARD,
    as_of: true,
};
const SHORT_POSITIONS: Source = Source {
    id: "markets/short-sale-report",
    provider: "J-Quants",
    relation: "short_positions",
    from_plan: STANDARD,
    as_of: true,
};
const SHORT_RATIO: Source = Source {
    id: "markets/short-ratio",
    provider: "J-Quants",
    relation: "short_ratio",
    from_plan: STANDARD,
    as_of: false,
};

/// The fields of the 決算短信 (`fins/summary`).
const SUMMARY_FIELDS: [&str; 29] = [
    "disclosed",
    "sales",
    "op",
    "np",
    "f_sales",
    "f_op",
    "f_np",
    "eq",
    "ta",
    "eps",
    "f_eps",
    "bps",
    "div",
    "f_div",
    "sales_yoy",
    "op_yoy",
    "np_yoy",
    "op_vs_forecast",
    "np_vs_forecast",
    "f_op_rev",
    "f_np_rev",
    "roe",
    "cfo",
    "cfi",
    "cff",
    "cash_eq",
    "accounting_standard",
    "consolidated",
    "restated",
];

/// The source a field of an interface comes from; `None` for a field this table does not
/// know (every field the checker accepts is known: test
/// `every_field_the_checker_accepts_has_its_source`). A field that reads the row of another
/// source to find its own (the sector's index by the instrument's sector) is listed under the
/// source of its values.
fn source_of_field(interface: &str, field: &str) -> Option<&'static Source> {
    Some(match interface {
        "sector33" => &MASTER,
        "usdjpy" => &USDJPY,
        _ => match field {
            "market_cap" => &VALUATION,
            "topix100" | "loanable" | "market_code" | "sector_code" => &MASTER,
            "earnings_in"
            | "earnings_in_sessions"
            | "earnings_in_1q"
            | "earnings_in_2q"
            | "earnings_in_3q"
            | "earnings_in_fy"
            | "next_period" => &EARNINGS_DATE,
            "open" | "high" | "low" | "close" | "volume" | "adj_open" | "adj_high" | "adj_low"
            | "adj_close" | "adj_volume" | "adjustment_factor" | "turnover" => &BARS,
            "last_period" => &SUMMARY,
            _ if SUMMARY_FIELDS.contains(&field) => &SUMMARY,
            _ if field.starts_with("margin_") => &MARGIN_INTEREST,
            _ if field.starts_with("alert_") => &MARGIN_ALERT,
            _ if field.starts_with("short_pos_") => &SHORT_POSITIONS,
            _ if field.starts_with("topix_") => &TOPIX,
            _ if field.starts_with("sector_index_") => &INDEX_BARS,
            _ if field.starts_with("sector_sell_") || field.starts_with("sector_short_") => {
                &SHORT_RATIO
            }
            _ => return None,
        },
    })
}

/// The sources a Strategy's reads need and, per source, what it reads from it (the DSL field
/// names; `universe: …` for a clause of the population). Every Strategy needs the daily bars
/// and the calendar to run at all.
fn needs(reads: &Reads) -> BTreeMap<&'static str, (&'static Source, BTreeSet<String>)> {
    let mut by: BTreeMap<&'static str, (&'static Source, BTreeSet<String>)> = BTreeMap::new();
    let mut add = |source: &'static Source, what: String| {
        let entry = by
            .entry(source.id)
            .or_insert_with(|| (source, BTreeSet::new()));
        if !what.is_empty() {
            entry.1.insert(what);
        }
    };
    add(&BARS, String::new());
    add(&CALENDAR, String::new());
    for (interface, field) in &reads.fields {
        if let Some(source) = source_of_field(interface, field) {
            add(source, field.clone());
        }
    }
    for (clause, source, used) in [
        ("universe: markets", &MASTER, reads.markets),
        ("universe: sectors", &MASTER, reads.sectors),
        ("universe: scales", &MASTER, reads.scales),
        ("universe: price", &BARS, reads.price_band),
    ] {
        if used {
            add(source, clause.to_owned());
        }
    }
    by
}

/// `date` shifted back by `years` calendar years (29 February → 28 February).
fn years_before(date: Date, years: i32) -> Date {
    let (y, m, d) = date.ymd();
    Date::from_ymd(y - years, m, d)
        .or_else(|| Date::from_ymd(y - years, m, d - 1))
        .unwrap_or(date)
}

/// The days a plan reaches on `today`: from `years` before the end to the end, which lags
/// `today` by the plan's delay.
fn window(plan: &Plan, today: Date) -> (Date, Date) {
    let end = Date(today.0 - 7 * plan.delay_weeks);
    (years_before(end, plan.years), end)
}

/// The days of `period` that the Lake's `range` does not hold: the days before its first row
/// and after its last (all of them without a row). Of a source whose row is read on the days
/// after it too (`as_of`), only the days before the first row.
fn gaps(period: (Date, Date), range: Option<(Date, Date)>, as_of: bool) -> Vec<Value> {
    let (from, to) = period;
    let gap = |kind: &str, a: Date, b: Date| json!({"kind": kind, "from": a.to_string(), "to": b.to_string()});
    let Some((first, last)) = range else {
        return vec![gap("no_rows", from, to)];
    };
    let mut out = Vec::new();
    if from < first {
        out.push(gap("before_first_row", from, Date(first.0 - 1).min(to)));
    }
    if to > last && !as_of {
        out.push(gap("after_last_row", Date(last.0 + 1).max(from), to));
    }
    out
}

/// The answer for a Strategy that reads `reads`, over `period` (the days asked; `None` when
/// none are known), the Lake's `coverage`, and the day `today`.
fn build(
    reads: &Reads,
    coverage: &[RelationCoverage],
    period: Option<(Date, Date)>,
    today: Date,
) -> Value {
    let held = |relation: &str| coverage.iter().find(|c| c.relation == relation);
    // The Lake's last day of daily bars is the day the system works as of (operations, the
    // daily compute and the reports follow it, not the clock), so how far it is from `today` is
    // a fact beside it: a Free Lake is some 12 weeks behind.
    let bars_last = held("daily_market").and_then(|c| c.range).map(|(_, b)| b);
    let list: Vec<Value> = needs(reads)
        .into_values()
        .map(|(source, fields)| {
            let lake = held(source.relation);
            let range = lake.and_then(|c| c.range);
            let plans: Value = match source.from_plan {
                None => Value::Null,
                Some(first) => PLANS
                    .iter()
                    .enumerate()
                    .map(|(i, plan)| {
                        let (start, end) = window(plan, today);
                        json!({
                            "plan": plan.name,
                            "provided": i >= first,
                            "reaches": {"from": start.to_string(), "to": end.to_string()},
                            "covers_period": period.map(|(a, b)| i >= first && start <= a && b <= end),
                        })
                    })
                    .collect(),
            };
            json!({
                "source": source.id,
                "provider": source.provider,
                "relation": source.relation,
                "reads": fields.into_iter().collect::<Vec<_>>(),
                "lake": {
                    "rows": lake.map_or(0, |c| c.rows),
                    "from": range.map(|(a, _)| a.to_string()),
                    "to": range.map(|(_, b)| b.to_string()),
                },
                "gaps": period.map_or_else(Vec::new, |p| gaps(p, range, source.as_of)),
                "plans": plans,
            })
        })
        .collect();
    json!({
        "period": period.map(|(a, b)| json!({"from": a.to_string(), "to": b.to_string()})),
        "today": today.to_string(),
        "data_last_day": bars_last.map(|d| d.to_string()),
        "days_before_today": bars_last.map(|d| today.0 - d.0),
        "needs": list,
        "plan_table": {
            "source": PLAN_TABLE_SOURCE,
            "checked_on": PLAN_TABLE_CHECKED_ON,
            "of": "Per plan, the days it reaches on `today` (Free: the window ends 12 weeks before today and starts 2 years before that; Light, Standard and Premium: 5, 10 and 20 years back to the latest day). A copy of the provider's page on the day above; the provider can change it, and the fetch task reads the days of the contract itself. Sources two relations share (`fins`: `fins/summary` and `fins/earnings-date`) are told apart by the plan table but not in the Lake, which holds one relation for both.",
        },
    })
}

/// `POST /api/strategies/data-check` `{definition | strategy_id+version, parameters?, from?,
/// to?}` → `{period, today, data_last_day, days_before_today, needs: [{source, provider, relation, reads, lake: {rows, from, to},
/// gaps: [{kind, from, to}], plans}], plan_table}`. `from`/`to` default to the days of the
/// daily bars the Lake holds. Nothing here refuses a Strategy: a definition that does not check
/// in every role is read as far as it does.
pub(crate) fn data_check(data_root: &Path, body: &Value) -> Answer {
    let definition = preview_definition(data_root, body)?;
    let parameters = features::parameter_values(body)?;
    let named: Vec<(&str, qrp_dsl::ParamValue)> =
        parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let view = features::open_view(data_root)?;
    let day = |key: &str| -> Result<Option<Date>, Response> {
        match &body[key] {
            Value::Null => Ok(None),
            Value::String(text) => Date::parse(text).map(Some).ok_or_else(|| {
                bad(
                    "INVALID_DATA_CHECK",
                    &format!("{key} は日付（YYYY-MM-DD）です"),
                )
            }),
            _ => Err(bad(
                "INVALID_DATA_CHECK",
                &format!("{key} は日付（YYYY-MM-DD）です"),
            )),
        }
    };
    let (asked_from, asked_to) = (day("from")?, day("to")?);
    let bars = view.daily_market_coverage();
    let period = match (
        asked_from.or(bars.map(|b| b.first)),
        asked_to.or(bars.map(|b| b.last)),
    ) {
        (Some(from), Some(to)) if from <= to => Some((from, to)),
        (Some(_), Some(_)) => {
            return Err(bad("INVALID_DATA_CHECK", "from は to より前の日です"));
        }
        _ => None,
    };
    let checked = Strategy::check(&definition, &named);
    let mut reads = Reads::default();
    for (_, program) in &checked.programs {
        reads.merge(program.reads());
    }
    for snapshot in &checked.snapshots {
        reads.merge(snapshot.program.reads());
    }
    let (today, _) = clock::jst_day_hour(clock::now_secs());
    let mut answer = build(&reads, &view.relation_coverage(), period, today);
    // Roles that did not check are not read, and the answer says so.
    answer["unchecked_roles"] = json!(checked.diagnostics.len());
    Ok(Response::json(200, &answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    fn reads(fields: &[(&'static str, &str)]) -> Reads {
        Reads {
            fields: fields.iter().map(|(i, f)| (*i, (*f).to_owned())).collect(),
            ..Reads::default()
        }
    }

    fn coverage(
        relation: &'static str,
        rows: usize,
        range: Option<(&str, &str)>,
    ) -> RelationCoverage {
        RelationCoverage {
            relation,
            rows,
            range: range.map(|(a, b)| (day(a), day(b))),
        }
    }

    #[test]
    fn a_field_is_read_from_its_source_and_every_strategy_needs_the_bars_and_the_calendar() {
        let by = needs(&reads(&[
            ("equity_bar", "close"),
            ("equity_bar", "market_cap"),
            ("equity_bar", "f_op"),
            ("equity_bar", "earnings_in"),
            ("equity_bar", "loanable"),
            ("usdjpy", "rate"),
        ]));
        let ids: Vec<&str> = by.keys().copied().collect();
        assert_eq!(
            ids,
            [
                "boj/FM08/FXERD04",
                "equities/bars/daily",
                "equities/master",
                "equities/valuation",
                "fins/earnings-date",
                "fins/summary",
                "markets/calendar"
            ]
        );
        assert_eq!(by["fins/summary"].1, BTreeSet::from(["f_op".to_owned()]));
        assert_eq!(
            by["fins/earnings-date"].1,
            BTreeSet::from(["earnings_in".to_owned()])
        );
        // Nothing read: the bars and the calendar alone.
        let alone = needs(&Reads::default());
        assert_eq!(alone.len(), 2);
        // A clause of the population is read from the master (or the bars, for a price band).
        let universe = needs(&Reads {
            markets: true,
            price_band: true,
            ..Reads::default()
        });
        assert_eq!(
            universe["equities/master"].1,
            BTreeSet::from(["universe: markets".to_owned()])
        );
        assert_eq!(
            universe["equities/bars/daily"].1,
            BTreeSet::from(["universe: price".to_owned()])
        );
    }

    #[test]
    fn the_days_the_lake_does_not_hold_are_told_before_and_after_its_rows() {
        let period = (day("2024-01-10"), day("2024-06-30"));
        let g =
            |range: Option<(&str, &str)>| gaps(period, range.map(|(a, b)| (day(a), day(b))), false);
        assert_eq!(g(Some(("2024-01-10", "2024-06-30"))), Vec::<Value>::new());
        assert_eq!(g(Some(("2023-01-01", "2025-01-01"))), Vec::<Value>::new());
        assert_eq!(
            g(Some(("2024-03-01", "2024-06-30"))),
            vec![json!({"kind": "before_first_row", "from": "2024-01-10", "to": "2024-02-29"})]
        );
        assert_eq!(
            g(Some(("2024-01-10", "2024-04-01"))),
            vec![json!({"kind": "after_last_row", "from": "2024-04-02", "to": "2024-06-30"})]
        );
        assert_eq!(g(Some(("2024-02-01", "2024-03-01"))).len(), 2, "both ends");
        // A Lake wholly outside the period lacks all of it, once.
        assert_eq!(
            g(Some(("2025-01-01", "2025-02-01"))),
            vec![json!({"kind": "before_first_row", "from": "2024-01-10", "to": "2024-06-30"})]
        );
        assert_eq!(
            g(None),
            vec![json!({"kind": "no_rows", "from": "2024-01-10", "to": "2024-06-30"})]
        );
        // A row that is read until the next one: the days after the last row are not lacking.
        let as_of = |a: &str, b: &str| gaps(period, Some((day(a), day(b))), true);
        assert_eq!(as_of("2024-01-05", "2024-04-01"), Vec::<Value>::new());
        assert_eq!(
            as_of("2024-03-01", "2024-04-01"),
            vec![json!({"kind": "before_first_row", "from": "2024-01-10", "to": "2024-02-29"})]
        );
        assert_eq!(gaps(period, None, true).len(), 1);
    }

    /// Every field the checker accepts of a Japanese stock has a source here (a field added
    /// later cannot be told as another source's), and the fields a plan above Free provides
    /// say so: a Lake without them tells which plan has them.
    #[test]
    fn every_field_the_checker_accepts_has_its_source() {
        for (field, _) in qrp_dsl::EQUITY_BAR_FIELDS {
            assert!(source_of_field("equity_bar", field).is_some(), "{field}");
        }
        assert!(source_of_field("equity_bar", "no_such_field").is_none());
        let of = |field: &str| {
            let source = source_of_field("equity_bar", field).unwrap();
            (source.relation, source.from_plan)
        };
        assert_eq!(of("sector_index_close"), ("index_bars", Some(2)));
        assert_eq!(of("topix_close"), ("index_topix", Some(1)));
        assert_eq!(of("margin_long"), ("margin_interest", Some(2)));
        assert_eq!(of("margin_age"), ("margin_interest", Some(2)));
        assert_eq!(of("alert_restricted"), ("margin_alert", Some(2)));
        assert_eq!(of("short_pos_ratio"), ("short_positions", Some(2)));
        assert_eq!(of("sector_sell_ex_short"), ("short_ratio", Some(2)));
        assert_eq!(of("sector_short_age"), ("short_ratio", Some(2)));
        assert_eq!(of("sector_code"), ("classification", Some(0)));
        assert_eq!(of("last_period"), ("fins", Some(0)));
        assert_eq!(of("roe"), ("fins", Some(0)));
        // A Light Lake that holds no sector index: all of the period, and the plans that have it.
        let period = (day("2024-01-10"), day("2024-06-30"));
        let answer = build(
            &reads(&[("equity_bar", "sector_index_close")]),
            &[coverage(
                "daily_market",
                10,
                Some(("2024-01-04", "2024-06-28")),
            )],
            Some(period),
            day("2024-07-01"),
        );
        let need = answer["needs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["source"] == "indices/bars/daily")
            .unwrap();
        assert_eq!(need["gaps"][0]["kind"], "no_rows");
        let provided: Vec<bool> = need["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["provided"].as_bool().unwrap())
            .collect();
        assert_eq!(provided, [false, false, true, true]);
    }

    #[test]
    fn each_plan_reaches_back_its_years_from_the_end_of_its_delay() {
        let today = day("2026-11-19");
        let free = window(&PLANS[0], today);
        // 12 weeks before 2026-11-19 is 2026-08-27; 2 years before that, 2024-08-27.
        assert_eq!(
            (free.0.to_string(), free.1.to_string()),
            ("2024-08-27".into(), "2026-08-27".into())
        );
        let light = window(&PLANS[1], today);
        assert_eq!(
            (light.0.to_string(), light.1.to_string()),
            ("2021-11-19".into(), "2026-11-19".into())
        );
        // 29 February back to a year without it.
        assert_eq!(years_before(day("2024-02-29"), 1).to_string(), "2023-02-28");
    }

    #[test]
    fn the_answer_says_per_plan_whether_it_provides_and_reaches_the_period() {
        let coverage = [
            coverage("daily_market", 100, Some(("2024-09-02", "2026-08-27"))),
            coverage("fins", 0, None),
        ];
        let answer = build(
            &reads(&[("equity_bar", "close"), ("equity_bar", "f_op")]),
            &coverage,
            Some((day("2023-06-01"), day("2026-08-27"))),
            day("2026-11-19"),
        );
        assert_eq!(answer["data_last_day"], json!("2026-08-27"));
        assert_eq!(answer["days_before_today"], json!(84));
        let list = answer["needs"].as_array().unwrap();
        let of = |source: &str| list.iter().find(|n| n["source"] == source).unwrap();
        let bars = of("equities/bars/daily");
        assert_eq!(
            bars["gaps"],
            json!([{"kind": "before_first_row", "from": "2023-06-01", "to": "2024-09-01"}])
        );
        assert_eq!(bars["lake"]["rows"], json!(100));
        let summary = of("fins/summary");
        assert_eq!(summary["lake"]["rows"], json!(0));
        assert_eq!(summary["gaps"][0]["kind"], json!("no_rows"));
        // Free reaches 2024-08-27..2026-08-27: the period (from 2023-06-01) starts before it.
        let covers: Vec<(String, bool)> = summary["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["plan"].as_str().unwrap().to_owned(),
                    p["covers_period"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            covers,
            [
                ("Free".to_owned(), false),
                ("Light".to_owned(), true),
                ("Standard".to_owned(), true),
                ("Premium".to_owned(), true)
            ]
        );
        // The Bank of Japan's rate is no plan's.
        let fx = build(&reads(&[("usdjpy", "rate")]), &[], None, day("2026-11-19"));
        let rate = fx["needs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["provider"] == "日本銀行")
            .unwrap();
        assert!(rate["plans"].is_null());
        assert!(fx["period"].is_null());
    }
}
