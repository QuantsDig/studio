//! The decision day's traded volume of an instrument, as the proposals screen shows it beside a
//! BUY: the stored, unadjusted shares; none when the day has no bar or no volume.
mod common;
use common::*;
use qrp_data::Date;
use qrp_strategy::session_volume;

#[test]
fn the_volume_of_a_day_is_the_stored_one_and_none_where_there_is_none() {
    let mut w = World::new("2024-06-03", "2024-06-14");
    w.row(A, 0, 1000.0, 1010.0, Some(1500.0), Some(1.0));
    w.row(A, 1, 1010.0, 1020.0, None, Some(1.0));
    // A split takes effect on session 2: the volume is as it was received, not restated.
    w.row(A, 2, 505.0, 510.0, Some(4000.0), Some(0.5));
    w.row(B, 0, 2000.0, 2000.0, Some(700.0), Some(1.0));
    w.classify(A);
    w.classify(B);
    let (_data, view) = w.open();
    let day = |text: &str| Date::parse(text).unwrap();
    assert_eq!(
        session_volume(&view, "JP_1301", day("2024-06-03")),
        Some(1500.0)
    );
    assert_eq!(
        session_volume(&view, "JP_1301", day("2024-06-04")),
        None,
        "a bar without a volume"
    );
    assert_eq!(
        session_volume(&view, "JP_1301", day("2024-06-05")),
        Some(4000.0)
    );
    assert_eq!(
        session_volume(&view, "JP_1302", day("2024-06-03")),
        Some(700.0)
    );
    assert_eq!(
        session_volume(&view, "JP_1302", day("2024-06-04")),
        None,
        "no bar of the day"
    );
    assert_eq!(
        session_volume(&view, "JP_9999", day("2024-06-03")),
        None,
        "no such instrument"
    );
}
