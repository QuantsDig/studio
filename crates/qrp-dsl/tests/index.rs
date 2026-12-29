//! `equity_bar` fields of the indices' bars (docs/spec/dsl.md, docs/spec/data.md §4.19):
//! TOPIX's bar of the session, and the bar of the index of the instrument's sector.

mod common;

use common::*;
use serde_json::json;

#[test]
fn index_fields_read_the_sessions_bar_of_topix_and_of_the_sectors_index() {
    // 2024-04-22 (Mon) .. 2024-04-26 (Fri).
    let mut w = World::new("2024-04-22", "2024-04-26");
    let s = w.sessions.clone();
    w.closes("72030", &vec![Some(1000.0); s.len()]);
    w.classify("72030", Some("3700"));
    w.closes("67580", &vec![Some(500.0); s.len()]);
    w.classify("67580", Some("3650"));
    // An instrument whose sector is none of the 33.
    w.closes("13010", &vec![Some(300.0); s.len()]);
    w.classify("13010", Some("9999"));
    for (t, d) in s.iter().enumerate() {
        let x = t as f64;
        // TOPIX: no bar on the third session.
        if t != 2 {
            w.topix(
                json!({"Date": d.to_string(), "O": 2700.0 + x, "H": 2720.0 + x,
                "L": 2690.0 + x, "C": 2710.0 + x}),
            );
        }
        // 輸送用機器 (3700) is `0050`: the close alone on the second session.
        if t == 1 {
            w.index(json!({"Date": d.to_string(), "Code": "0050", "C": "4100"}));
        } else {
            w.index(
                json!({"Date": d.to_string(), "Code": "0050", "O": 4000.0 + x,
                "H": 4020.0 + x, "L": 3990.0 + x, "C": 4010.0 + x}),
            );
        }
        // 電気機器 (3650) is `004F`: no bar on the last session. Another index is not read.
        if t != 4 {
            w.index(json!({"Date": d.to_string(), "Code": "004F", "C": 3000.0 + x}));
        }
        w.index(json!({"Date": d.to_string(), "Code": "0028", "C": 1.0}));
    }
    let (_root, view) = w.open();
    let ids = ["JP_7203", "JP_6758", "JP_1301"];
    let run_from = |source: &str, from: usize| {
        run(
            &view,
            &format!("input primary c: equity_bar\n{source}"),
            s[from],
            *s.last().unwrap(),
            &ids,
        )
    };

    let topix = run_from("c.topix_close", 0);
    let expected = [
        Ok(2710.0),
        Ok(2711.0),
        Err("MISSING_ROW"),
        Ok(2713.0),
        Ok(2714.0),
    ];
    for lane in &topix {
        assert_values(lane, &expected);
    }
    assert_values(
        &run_from("c.topix_high - c.topix_low + c.topix_open", 3)[0],
        &[Ok(2733.0), Ok(2734.0)],
    );

    let close = run_from("c.sector_index_close", 0);
    assert_values(
        &close[0],
        &[Ok(4010.0), Ok(4100.0), Ok(4012.0), Ok(4013.0), Ok(4014.0)],
    );
    assert_values(
        &close[1],
        &[
            Ok(3000.0),
            Ok(3001.0),
            Ok(3002.0),
            Ok(3003.0),
            Err("MISSING_ROW"),
        ],
    );
    assert_values(&close[2], &[Err("MISSING_ROW"); 5]);
    // A price the bar does not tell is a missing value.
    let open = run_from("c.sector_index_open", 0);
    assert_values(
        &open[0],
        &[
            Ok(4000.0),
            Err("MISSING_VALUE"),
            Ok(4002.0),
            Ok(4003.0),
            Ok(4004.0),
        ],
    );
    assert_values(
        &open[1],
        &[Err("MISSING_VALUE"); 4]
            .iter()
            .copied()
            .chain([Err("MISSING_ROW")])
            .collect::<Vec<_>>(),
    );
    // Evaluated from a later session, the same values.
    assert_values(
        &run_from("c.sector_index_close / c.topix_close", 3)[0],
        &[Ok(4013.0 / 2713.0), Ok(4014.0 / 2714.0)],
    );
}
