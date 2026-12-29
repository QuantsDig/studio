//! The stretches a row of swing points falls into (docs/spec/qql.md §2.11b, `segments`).
//!
//! A point is compared with the point of its side before it (a peak with the peak before, a
//! valley with the valley before): higher, lower, or the same height. While the newest peak
//! and the newest valley are both higher the points run up, while both are lower they run
//! down, and otherwise they do neither. A stretch is the points of one run. It carries what
//! was counted and measured of it and no name: what a stretch is called is the reader's.

use qrp_dsl::SwingPoint;

/// A point against the point of its side before it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Higher,
    Lower,
    Same,
}

/// How the peaks and the valleys of a stretch run.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Run {
    /// Each peak and each valley above the one before.
    Up,
    /// Each below the one before.
    Down,
    /// Neither.
    Neither,
}

/// A stretch: the points `first..=last` of the row.
#[derive(Clone, PartialEq, Debug)]
pub struct Segment {
    pub first: usize,
    pub last: usize,
    pub run: Run,
    /// Nothing ended it yet: the next point may lengthen it or end it.
    pub open: bool,
}

/// Point `i` (2 or later) against point `i - 2`. The same height: within `same_within` of
/// the leg between them and the point before (`i - 2` to `i - 1`).
pub fn step(points: &[SwingPoint], i: usize, same_within: f64) -> Step {
    let slack = same_within * (points[i - 1].price - points[i - 2].price).abs();
    let moved = points[i].price - points[i - 2].price;
    if moved > slack {
        Step::Higher
    } else if moved < -slack {
        Step::Lower
    } else {
        Step::Same
    }
}

/// The stretches of `points` (alternating peaks and valleys, oldest first), in order; each
/// begins at the point the one before ends at. A run up is from the valley it rose from to
/// its highest peak, a run down from the peak it fell from to its lowest valley: the longest
/// row of points in which every point is above (below) the point of its side before it in
/// the row. What lies between two runs is a stretch of neither. The last stretch is open.
pub fn segments(points: &[SwingPoint], same_within: f64) -> Vec<Segment> {
    let m = points.len();
    let mut found: Vec<Segment> = Vec::new();
    if m == 0 {
        return found;
    }
    // The run at point `i` (3 or later): by it and the point before, one of each side.
    let run_at = |i: usize| match (
        step(points, i, same_within),
        step(points, i - 1, same_within),
    ) {
        (Step::Higher, Step::Higher) => Run::Up,
        (Step::Lower, Step::Lower) => Run::Down,
        _ => Run::Neither,
    };
    let mut end = 0;
    let mut i = 3;
    while i < m {
        let run = run_at(i);
        if run == Run::Neither {
            i += 1;
            continue;
        }
        let a = i;
        while i + 1 < m && run_at(i + 1) == run {
            i += 1;
        }
        let b = i;
        // A run up rose from a valley and ends at a peak; a run down the other way.
        let ends_at_peak = run == Run::Up;
        let from = if points[a - 2].peak == ends_at_peak {
            a - 3
        } else {
            a - 2
        }
        .max(end);
        let open = b == m - 1;
        let to = if open || points[b].peak == ends_at_peak {
            b
        } else {
            b - 1
        };
        if from > end || (found.is_empty() && from > 0) {
            found.push(Segment {
                first: end,
                last: from,
                run: Run::Neither,
                open: false,
            });
        }
        found.push(Segment {
            first: from,
            last: to,
            run,
            open,
        });
        end = to;
        i += 1;
    }
    if found.last().is_none_or(|last| !last.open) {
        found.push(Segment {
            first: end,
            last: m - 1,
            run: Run::Neither,
            open: true,
        });
    }
    found
}

/// The steps counted in a stretch, of the points compared with a point of the stretch:
/// `[higher, lower, same]` of its peaks and of its valleys.
pub fn counts(points: &[SwingPoint], segment: &Segment, same_within: f64) -> [[usize; 3]; 2] {
    let mut counts = [[0; 3]; 2];
    for i in segment.first + 2..=segment.last {
        let side = usize::from(!points[i].peak);
        counts[side][match step(points, i, same_within) {
            Step::Higher => 0,
            Step::Lower => 1,
            Step::Same => 2,
        }] += 1;
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Alternating points of `prices`, the first a valley.
    fn row(prices: &[f64]) -> Vec<SwingPoint> {
        prices
            .iter()
            .enumerate()
            .map(|(i, price)| SwingPoint {
                peak: i % 2 == 1,
                price: *price,
                bar: i * 10,
            })
            .collect()
    }

    fn spans(points: &[SwingPoint]) -> Vec<(usize, usize, Run, bool)> {
        segments(points, 0.1)
            .into_iter()
            .map(|s| (s.first, s.last, s.run, s.open))
            .collect()
    }

    #[test]
    fn a_rise_a_stretch_of_neither_and_a_fall_are_cut_at_their_extremes() {
        // Up: valleys 100, 102, 104 and peaks 105, 107, 109. Then a lower peak (108) over a
        // higher valley (105). From that peak on every peak and every valley is below the
        // one before it in the stretch: the fall is from it.
        let points = row(&[
            100.0, 105.0, 102.0, 107.0, 104.0, 109.0, 105.0, 108.0, 106.0, 107.5, 103.0, 105.0,
            101.0, 103.0, 99.0,
        ]);
        assert_eq!(
            spans(&points),
            [
                (0, 5, Run::Up, false),
                (5, 7, Run::Neither, false),
                (7, 14, Run::Down, true),
            ]
        );
        // Each stretch begins where the one before ends, and they cover the row.
        let found = segments(&points, 0.1);
        assert!(found.windows(2).all(|w| w[0].last == w[1].first));
        assert_eq!((found[0].first, found.last().unwrap().last), (0, 14));
        // Counted inside a stretch only: the rise has two higher peaks and two higher
        // valleys, the stretch of neither one lower peak, the fall only lower ones.
        assert_eq!(counts(&points, &found[0], 0.1), [[2, 0, 0], [2, 0, 0]]);
        assert_eq!(counts(&points, &found[1], 0.1), [[0, 1, 0], [0, 0, 0]]);
        assert_eq!(counts(&points, &found[2], 0.1), [[0, 3, 0], [0, 3, 0]]);
    }

    #[test]
    fn a_turn_at_one_point_leaves_no_stretch_between() {
        // Down to 90, then up: the fall ends and the rise begins at the valley 90.
        let points = row(&[
            100.0, 104.0, 97.0, 101.0, 94.0, 98.0, 90.0, 99.0, 93.0, 102.0, 96.0,
        ]);
        // The first valley and peak come before anything can be compared.
        assert_eq!(
            spans(&points),
            [
                (0, 1, Run::Neither, false),
                (1, 6, Run::Down, false),
                (6, 10, Run::Up, true),
            ]
        );
    }

    #[test]
    fn the_same_height_is_neither_higher_nor_lower() {
        // Peaks at 105 again and again, valleys at 100: a box. A peak within a tenth of the
        // leg (0.5) of the peak before is the same height.
        let points = row(&[100.0, 105.0, 100.2, 105.3, 99.9, 104.8, 100.1, 105.2]);
        assert_eq!(spans(&points), [(0, 7, Run::Neither, true)]);
        let found = segments(&points, 0.1);
        assert_eq!(counts(&points, &found[0], 0.1), [[0, 0, 3], [0, 0, 3]]);
        // With no slack they are higher and lower by turns, and still no run.
        assert_eq!(counts(&points, &found[0], 0.0)[0][2], 0);
    }

    #[test]
    fn few_points_are_one_open_stretch_and_none_is_none() {
        assert_eq!(spans(&row(&[])), []);
        assert_eq!(spans(&row(&[100.0])), [(0, 0, Run::Neither, true)]);
        assert_eq!(
            spans(&row(&[100.0, 105.0, 102.0])),
            [(0, 2, Run::Neither, true)]
        );
    }

    #[test]
    fn a_point_added_changes_only_the_open_stretch() {
        let prices = [
            100.0, 105.0, 102.0, 107.0, 104.0, 109.0, 105.0, 108.0, 106.0, 107.5, 103.0, 105.0,
            101.0, 103.0, 99.0, 104.0, 100.0, 106.0,
        ];
        for n in 1..prices.len() {
            let before = segments(&row(&prices[..n]), 0.1);
            let after = segments(&row(&prices[..n + 1]), 0.1);
            // Every stretch that had ended is still there as it was.
            let ended = &before[..before.len() - 1];
            assert_eq!(&after[..ended.len()], ended, "at {n}");
        }
    }
}
