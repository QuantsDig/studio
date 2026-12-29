//! The runs of a sweep (`qrp_qql::fx_trial::briefs`, a chunk of bars at a time) whose entries and exits are crosses of
//! two means follow the signs of the means (`Signals::packed`); what they say is what the single trial says
//! (`qrp_qql::fx_trial::run`, over columns of cells made whole): the summary of every run, over synthetic bars on
//! the grid, with stops, take-profits and most bars, and over a period that is several chunks.

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar};
use qrp_qql::fx_search::with_chunk_bars;
use qrp_qql::fx_trial::{self, briefs, compile, packed_chunks, packs_moving_stops};
use serde_json::{Value, json};

fn world(days: i64) -> (tempfile::TempDir, qrp_data::View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first =
        (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;
    let text = |x: f64| -> f64 { format!("{x:.5}").parse().unwrap() };
    let mut seed = 12345u64;
    let mut count = 150_000_i64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as i64
    };
    let bars: Vec<FxBar> = (0..days * 1440)
        .filter(|m| !matches!((m / 1440) % 7, 2 | 3))
        .map(|m| {
            let open = count;
            count += next() % 15 - 7 - (count - 150_000) / 4000;
            let high = open.max(count) + next() % 4;
            let low = open.min(count) - next() % 4;
            let bid = [open, high, low, count].map(|c| text(c as f64 * 0.001));
            FxBar {
                open_time: first + m * FX_MINUTE_MICROS,
                bid,
                ask: bid.map(|b| text(b + 0.004)),
            }
        })
        .collect();
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

/// The count of chunks followed from signs is the process's: the tests that read it go one at a time.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn query(fast: i64, slow: i64, stops: bool, exit_form: usize) -> Value {
    let (f, s) = (
        format!("rolling_mean(m.close, {fast})"),
        format!("rolling_mean(m.close, {slow})"),
    );
    let exits = [
        format!("{f} < {s}"),
        format!("{f} < {s} & lag({f}, 1) >= lag({s}, 1)"),
    ];
    let mut long = json!({
        "entry": format!("{f} > {s} & lag({f}, 1) <= lag({s}, 1)"),
        "exit": exits[exit_form % 2],
    });
    let mut short = json!({
        "entry": format!("{f} < {s} & lag({f}, 1) >= lag({s}, 1)"),
        "exit": format!("{f} > {s}"),
    });
    if stops {
        for side in [&mut long, &mut short] {
            side["stop_loss"] = json!(0.0004);
            side["take_profit"] = json!(0.0008);
            side["max_bars"] = json!(200);
        }
    }
    json!({"kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
        "from": "2024-02-29T06:00", "to": "2024-03-14T06:00", "slippage_bps": 0,
        "long": long, "short": short})
}

#[test]
fn a_sweep_that_follows_the_signs_says_what_the_single_trial_says() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_root, view) = world(16);
    let before = packed_chunks();
    let mut taken = 0;
    for (fast, slow, stops, exit_form) in [
        (5, 20, false, 0),
        (5, 20, true, 0),
        (8, 33, true, 1),
        (3, 10, false, 1),
        (12, 60, true, 0),
        (2, 7, true, 1),
    ] {
        let trial = compile(&query(fast, slow, stops, exit_form)).unwrap();
        let want = fx_trial::run(&view, &trial).unwrap();
        // Chunks of different lengths: the answer does not depend on them.
        for chunk in [None, Some(700), Some(4096)] {
            let mut rows = Vec::new();
            let before_one = packed_chunks();
            let mut work = || {
                briefs(&view, &[&trial], 1, false, None, None, &mut |one| {
                    rows.push(one)
                })
                .unwrap()
            };
            match chunk {
                Some(bars) => with_chunk_bars(bars, work),
                None => work(),
            }
            taken += packed_chunks() - before_one;
            assert_eq!(rows.len(), 1);
            assert_eq!(
                rows[0]["summary"]["all"], want["summary"]["all"],
                "{fast}/{slow} stops {stops} exit {exit_form} chunk {chunk:?}"
            );
        }
    }
    // The signs were what was followed (not the cells), in chunks of every length.
    assert!(packed_chunks() > before && taken > 6, "{taken}");
}

/// A rule that moves its stop (`stop_trail`, `stop_breakeven`) is followed from signs where the machine does that
/// ([`packs_moving_stops`]) and from columns of cells where it does not: either way a sweep says what the single
/// trial says.
#[test]
fn a_sweep_with_a_moving_stop_says_what_the_single_trial_says_by_either_road() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_root, view) = world(16);
    for (fast, slow, key, level) in [
        (5, 20, "stop_trail", 0.0004),
        (8, 33, "stop_breakeven", 0.0003),
        (3, 10, "stop_trail", 0.0002),
    ] {
        let mut query = query(fast, slow, true, 0);
        for side in ["long", "short"] {
            query[side][key] = json!(level);
        }
        let trial = compile(&query).unwrap();
        let want = fx_trial::run(&view, &trial).unwrap();
        let before = packed_chunks();
        let mut rows = Vec::new();
        briefs(&view, &[&trial], 1, false, None, None, &mut |one| {
            rows.push(one)
        })
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]["summary"]["all"], want["summary"]["all"],
            "{fast}/{slow} {key}"
        );
        assert_eq!(
            packed_chunks() > before,
            packs_moving_stops(),
            "{fast}/{slow} {key}: the road taken"
        );
    }
}
