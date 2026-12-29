//! The screen's door to the trading units (docs/spec/data.md §4.25): what the Data Plane's
//! `jpx.lot_size.v1` says, the unit a run counts each named instrument in, and a person's
//! word for one instrument at a time, so that nobody has to write a CSV file for the two
//! funds a Strategy names. A unit is told at this machine's own screen only: it changes the
//! quantities of every later run.

use std::path::Path;

use qrp_data::{Date, LOT_SIZE_RELATION, LotSize, LotSource, View};
use serde_json::{Value, json};

use crate::features;
use crate::http::Response;

type Answer = Result<Response, Response>;

/// The unit of an instrument nobody told a unit of.
const USUAL: u64 = 100;

/// The day a row told without `from` holds from: the person knows the unit of today and no
/// history of it, and a run counts in the unit in force on its last session.
const FROM_THE_START: &str = "1970-01-01";

/// The rows one `POST` may tell.
const ROWS_MAX: usize = 64;

fn bad(message: &str) -> Response {
    Response::error(400, "INVALID_LOT_SIZE", message)
}

fn row_json(row: &LotSize) -> Value {
    json!({"code": row.code, "from": row.from, "shares": row.shares})
}

/// The unit of each of `codes` on `day` and who said it: `person` for a row of the relation
/// (an empty one says the usual unit), `bundled` for a row of the table the build carries
/// where a person said nothing, `usual` without either.
pub fn units_on<'a>(view: &View, codes: impl Iterator<Item = &'a str>, day: Date) -> Vec<Value> {
    let said = qrp_data::lot_units_on(view, day);
    codes
        .map(|code| {
            let told = said
                .binary_search_by(|(c, _, _)| c.as_str().cmp(code))
                .ok()
                .map(|at| (said[at].1, said[at].2));
            json!({
                "code": code,
                "shares": told.map_or(USUAL, |(shares, _)| shares.unwrap_or(USUAL)),
                "source": match told {
                    Some((_, LotSource::Person)) => "person",
                    Some((_, LotSource::Bundled)) => "bundled",
                    None => "usual",
                },
            })
        })
        .collect()
}

/// `GET /api/lot-sizes`: every row kept, in (code, day) order, and under `bundled` the rows
/// of the table the build carries (read where `rows` say nothing of a code).
pub fn read(data_root: &Path) -> Answer {
    let view = features::open_view(data_root)?;
    let rows: Vec<Value> = qrp_data::lot_sizes(&view).iter().map(row_json).collect();
    let bundled: Vec<Value> = qrp_data::bundled_lot_sizes().iter().map(row_json).collect();
    Ok(Response::json(
        200,
        &json!({
            "relation": LOT_SIZE_RELATION,
            "usual": USUAL,
            "rows": rows,
            "bundled": bundled,
        }),
    ))
}

/// `POST /api/lot-sizes` `{"rows": [{"code", "shares", "from"?}]}`: `shares` null takes the
/// code back to the usual unit, `from` left out is the start. Rows are only added (the
/// relation is append-only); the answer is what is then kept.
pub fn tell(data_root: &Path, body: &Value) -> Answer {
    crate::demo::refuse_while_active(data_root, "売買単位の入力")?;
    let asked = body
        .get("rows")
        .and_then(Value::as_array)
        .filter(|rows| !rows.is_empty() && rows.len() <= ROWS_MAX)
        .ok_or_else(|| bad("rows は 1 から 64 個の {code, shares, from} です"))?;
    // The checks of a file's rows are the checks of these: one text, one parser.
    let mut text = String::from("code,from,shares\n");
    for row in asked {
        let code = row["code"]
            .as_str()
            .ok_or_else(|| bad("code は4文字の銘柄コードです"))?;
        let from = match &row["from"] {
            Value::Null => FROM_THE_START,
            Value::String(from) => from.as_str(),
            _ => return Err(bad("from は YYYY-MM-DD です")),
        };
        let shares = match &row["shares"] {
            Value::Null => String::new(),
            Value::Number(shares) if shares.is_u64() => shares.to_string(),
            _ => return Err(bad("shares は整数です（null は既定に戻す）")),
        };
        if [code, from]
            .iter()
            .any(|cell| cell.contains([',', '\n', '\r']))
        {
            return Err(bad("code と from に区切りの文字は書けません"));
        }
        text.push_str(&format!("{code},{from},{shares}\n"));
    }
    let rows = qrp_data::parse_lot_sizes(&text).map_err(|message| bad(&message))?;
    let plane = qrp_data::DataPlane::new(data_root);
    let added = qrp_data::add_lot_sizes(
        &plane,
        &rows,
        i64::try_from(crate::clock::now_millis())
            .unwrap_or(i64::MAX)
            .saturating_mul(1_000),
    )
    .map_err(features::data_plane_error)?;
    let view = plane.open_view().map_err(features::data_plane_error)?;
    let kept: Vec<Value> = qrp_data::lot_sizes(&view).iter().map(row_json).collect();
    Ok(Response::json(
        200,
        &json!({"added": added.added, "same": added.same, "rows": kept}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(answer: Answer) -> (u16, Value) {
        let response = answer.unwrap_or_else(|response| response);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// A person tells the unit of one instrument at a time; a run counts a named instrument
    /// in the unit in force on its last session and says who told it.
    #[test]
    fn a_unit_told_at_the_screen_is_the_unit_of_the_named_instrument() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (status, kept) = body(read(root));
        assert_eq!((status, &kept["rows"]), (200, &json!([])));

        let told = json!({"rows": [
            {"code": "1570", "shares": 1},
            {"code": "1357", "shares": 10, "from": "2024-12-16"},
        ]});
        let (status, answer) = body(tell(root, &told));
        assert_eq!(
            (status, &answer["added"], &answer["same"]),
            (200, &json!(2), &json!(0))
        );
        assert_eq!(
            answer["rows"],
            json!([
                {"code": "1357", "from": "2024-12-16", "shares": 10},
                {"code": "1570", "from": "1970-01-01", "shares": 1},
            ])
        );
        // The same word again adds nothing.
        let (_, again) = body(tell(root, &told));
        assert_eq!((&again["added"], &again["same"]), (&json!(0), &json!(2)));

        let view = features::open_view(root).unwrap_or_else(|_| panic!("the view opens"));
        let on = |day: &str| {
            units_on(
                &view,
                ["1357", "1570", "7203"].into_iter(),
                Date::parse(day).unwrap(),
            )
        };
        assert_eq!(
            on("2024-12-13"),
            vec![
                json!({"code": "1357", "shares": 100, "source": "usual"}),
                json!({"code": "1570", "shares": 1, "source": "person"}),
                json!({"code": "7203", "shares": 100, "source": "usual"}),
            ]
        );
        assert_eq!(
            on("2024-12-16")[0],
            json!({"code": "1357", "shares": 10, "source": "person"})
        );
        drop(view);

        // Back to the usual unit: a person's word too.
        let back = json!({"rows": [{"code": "1570", "shares": null}]});
        assert_eq!(body(tell(root, &back)).1["added"], 1);
        let view = features::open_view(root).unwrap_or_else(|_| panic!("the view opens"));
        assert_eq!(
            units_on(
                &view,
                ["1570"].into_iter(),
                Date::parse("2024-12-16").unwrap()
            ),
            vec![json!({"code": "1570", "shares": 100, "source": "person"})]
        );
    }

    /// A row is checked as a file's is.
    #[test]
    fn a_unit_is_refused_when_it_is_not_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for rows in [
            json!([]),
            json!([{"code": "15700", "shares": 1}]),
            json!([{"code": "1570", "shares": 0}]),
            json!([{"code": "1570", "shares": 1.5}]),
            json!([{"code": "1570", "shares": 1, "from": "2024-12"}]),
            json!([{"code": "1570", "shares": 1}, {"code": "1570", "shares": 10}]),
            json!([{"code": "1570,x", "shares": 1}]),
        ] {
            let (status, refused) = body(tell(root, &json!({"rows": rows})));
            assert_eq!(
                (status, &refused["error"]["code"]),
                (400, &json!("INVALID_LOT_SIZE")),
                "{rows}"
            );
        }
        assert_eq!(body(read(root)).1["rows"], json!([]));
    }
}
