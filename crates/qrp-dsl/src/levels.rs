//! The price levels an expression compares against (docs/spec/strategy.md §6, preview/trace):
//! the subexpressions a chart can draw on the price axis. The unit alone does not tell them:
//! `rolling_std(s.adj_close, 20)` is in yen too, but it is a width, not a place on the axis.

use crate::check::Program;
use crate::functions::Function;
use crate::syntax::{BinaryOp, NodeId, NodeKind, POSITION, UnaryOp};
use crate::types::{Base, Kind, Scope, Unit};

const PRICE_FIELDS: [&str; 8] = [
    "open",
    "high",
    "low",
    "close",
    "adj_open",
    "adj_high",
    "adj_low",
    "adj_close",
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    /// A price field, or a lag of one: already on the chart as the candles.
    Field,
    /// A place on the price axis.
    Level,
    /// A distance on the price axis.
    Width,
    /// Two prices multiplied (`x * s.close / s.adj_close` divides one back out).
    Product,
    /// A constant or a ratio.
    Scale,
    Other,
}

fn is_place(shape: Shape) -> bool {
    matches!(shape, Shape::Field | Shape::Level)
}

fn shape_of(program: &Program, id: NodeId, shapes: &[Shape]) -> Shape {
    let node = &program.source().ast.nodes[id];
    if program.constant(id).is_some() {
        return Shape::Scale;
    }
    if let Kind::Number(unit) = &program.node_type(id).kind
        && unit.is_ratio()
    {
        return Shape::Scale;
    }
    match &node.kind {
        NodeKind::Field {
            alias,
            field: Some(field),
        } if alias != POSITION && PRICE_FIELDS.contains(&field.as_str()) => Shape::Field,
        NodeKind::Unary(UnaryOp::Neg, operand) if shapes[*operand] == Shape::Width => Shape::Width,
        NodeKind::Binary(op, left, right) => {
            let (a, b) = (shapes[*left], shapes[*right]);
            match op {
                BinaryOp::Add if is_place(a) && b == Shape::Width => Shape::Level,
                BinaryOp::Add if a == Shape::Width && is_place(b) => Shape::Level,
                BinaryOp::Sub if is_place(a) && b == Shape::Width => Shape::Level,
                BinaryOp::Sub if is_place(a) && is_place(b) => Shape::Width,
                BinaryOp::Add | BinaryOp::Sub if a == Shape::Width && b == Shape::Width => {
                    Shape::Width
                }
                BinaryOp::Mul if is_place(a) && is_place(b) => Shape::Product,
                BinaryOp::Mul if a == Shape::Scale && is_place(b) => Shape::Level,
                BinaryOp::Mul if is_place(a) && b == Shape::Scale => Shape::Level,
                BinaryOp::Mul if a == Shape::Scale && b == Shape::Width => Shape::Width,
                BinaryOp::Mul if a == Shape::Width && b == Shape::Scale => Shape::Width,
                BinaryOp::Div if is_place(a) && b == Shape::Scale => Shape::Level,
                BinaryOp::Div if a == Shape::Width && b == Shape::Scale => Shape::Width,
                BinaryOp::Div if a == Shape::Product && is_place(b) => Shape::Level,
                _ => Shape::Other,
            }
        }
        NodeKind::Call(function, args) => {
            let arg = |k: usize| args[k].map_or(Shape::Other, |a| shapes[a]);
            match function {
                Function::Lag => arg(0),
                Function::RollingMean
                | Function::Wma
                | Function::RollingMin
                | Function::RollingMax
                | Function::Ema
                | Function::WilderMean
                | Function::CumulativeMax
                | Function::MonthStart => follow(arg(0)),
                Function::ValueWhen
                | Function::MinSince
                | Function::MaxSince
                | Function::MeanSince => follow(arg(1)),
                Function::Max | Function::Min if is_place(arg(0)) && is_place(arg(1)) => {
                    Shape::Level
                }
                Function::RollingStd | Function::RollingMeanAbsDev | Function::Difference
                    if is_place(arg(0)) || arg(0) == Shape::Width =>
                {
                    Shape::Width
                }
                Function::Abs if arg(0) == Shape::Width => Shape::Width,
                _ => Shape::Other,
            }
        }
        _ => Shape::Other,
    }
}

/// What a function that keeps its input's scale makes of it.
fn follow(input: Shape) -> Shape {
    match input {
        Shape::Field | Shape::Level => Shape::Level,
        Shape::Width => Shape::Width,
        _ => Shape::Other,
    }
}

fn children(program: &Program, id: NodeId) -> Vec<NodeId> {
    match &program.source().ast.nodes[id].kind {
        NodeKind::Unary(_, operand) => vec![*operand],
        NodeKind::Binary(_, left, right) => vec![*left, *right],
        // The condition of an event says when the event is, not a place to compare with.
        NodeKind::Call(Function::BarsSince, _) => Vec::new(),
        NodeKind::Call(
            Function::ValueWhen | Function::MinSince | Function::MaxSince | Function::MeanSince,
            args,
        ) => args[1].into_iter().collect(),
        NodeKind::Call(_, args) => args.iter().flatten().copied().collect(),
        _ => Vec::new(),
    }
}

/// Which line of a Bollinger band a level is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BandLine {
    Upper,
    Middle,
    Lower,
}

/// A line to draw on the price axis.
#[derive(Clone, Debug)]
pub struct PriceLevel {
    pub program: Program,
    /// What the line is, in the words of a chart (`20日線`); the expression when no name fits.
    pub name: String,
    pub band: Option<BandLine>,
}

/// The series, window and width of a band.
struct Band {
    series: String,
    window: String,
    width: f64,
}

/// The two expressions of a window over a series, when both are written the same.
fn same_window(
    program: &Program,
    mean: &[Option<NodeId>],
    std: &[Option<NodeId>],
) -> Option<(String, String)> {
    let text = |id: NodeId| program.rooted_at(id).expression_text().to_owned();
    let (series, window) = (text((*mean.first()?)?), text((*mean.get(1)?)?));
    (series == text((*std.first()?)?) && window == text((*std.get(1)?)?))
        .then_some((series, window))
}

/// A number of standard deviations: `k * rolling_std(x, w)`, `rolling_std(x, w) * k` or the bare
/// `rolling_std(x, w)`, as the arguments of its `rolling_std` and `k`.
fn scaled_std(program: &Program, id: NodeId) -> Option<(&[Option<NodeId>], f64)> {
    let nodes = &program.source().ast.nodes;
    match &nodes[id].kind {
        NodeKind::Call(Function::RollingStd, args) => Some((args, 1.0)),
        NodeKind::Binary(BinaryOp::Mul, left, right) => {
            let (std, k) = if program.constant(*left).is_some() {
                (*right, *left)
            } else {
                (*left, *right)
            };
            match &nodes[std].kind {
                NodeKind::Call(Function::RollingStd, args) => Some((args, program.constant(k)?)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The band of node `id`: the mean with its width added or taken away, or a z-score of a price
/// (which holds the same band inside it; it says no width, so the usual 2).
fn band_at(program: &Program, id: NodeId, shapes: &[Shape]) -> Option<Band> {
    let nodes = &program.source().ast.nodes;
    match &nodes[id].kind {
        NodeKind::Binary(BinaryOp::Add | BinaryOp::Sub, left, right) => {
            let NodeKind::Call(Function::RollingMean, mean) = &nodes[*left].kind else {
                return None;
            };
            let (std, width) = scaled_std(program, *right)?;
            if !is_place(shapes[(*mean.first()?)?]) {
                return None;
            }
            let (series, window) = same_window(program, mean, std)?;
            Some(Band {
                series,
                window,
                width,
            })
        }
        NodeKind::Call(Function::RollingZscore, args) => {
            let (series, window) = ((*args.first()?)?, (*args.get(1)?)?);
            is_place(shapes[series]).then(|| Band {
                series: program.rooted_at(series).expression_text().to_owned(),
                window: program.rooted_at(window).expression_text().to_owned(),
                width: 2.0,
            })
        }
        _ => None,
    }
}

/// A chart's word for a level: its function and window, a lag in front.
fn level_name(program: &Program, id: NodeId) -> String {
    let text = |id: NodeId| program.rooted_at(id).expression_text().to_owned();
    match &program.source().ast.nodes[id].kind {
        NodeKind::Call(Function::Lag, args) => match (args[0], args[1]) {
            (Some(x), Some(n)) => format!("{}日前の{}", text(n), level_name(program, x)),
            _ => text(id),
        },
        NodeKind::Call(function, args) => {
            let window = args.get(1).copied().flatten().map(text).unwrap_or_default();
            match function {
                Function::RollingMean => format!("{window}日線"),
                Function::Ema => format!("EMA{window}"),
                Function::Wma => format!("WMA{window}"),
                Function::RollingMax => format!("{window}日高値"),
                Function::RollingMin => format!("{window}日安値"),
                Function::CumulativeMax => "最高値".to_owned(),
                Function::MonthStart => "月初の値".to_owned(),
                Function::ValueWhen => "条件の日の値".to_owned(),
                Function::MinSince => "条件の日からの最安値".to_owned(),
                Function::MaxSince => "条件の日からの最高値".to_owned(),
                Function::MeanSince => "条件の日からの平均".to_owned(),
                _ => text(id),
            }
        }
        _ => text(id),
    }
}

impl Program {
    /// A program of the same declarations and parameter values for another expression.
    fn with_expression(&self, expression: &str) -> Option<Program> {
        let canonical = self.canonical();
        let declarations = canonical.rsplit_once('\n')?.0;
        let values: Vec<(&str, _)> = self.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
        Program::compile_shared(
            &format!("{declarations}\n{expression}"),
            self.mode(),
            &values,
        )
        .ok()
    }

    fn band_levels(&self, band: &Band) -> Vec<PriceLevel> {
        let Band {
            series,
            window,
            width,
        } = band;
        let mean = format!("rolling_mean({series}, {window})");
        let std = format!("{width} * rolling_std({series}, {window})");
        [
            (
                format!("{mean} + {std}"),
                format!("+{width}σ（{window}日）"),
                BandLine::Upper,
            ),
            (mean.clone(), format!("{window}日線"), BandLine::Middle),
            (
                format!("{mean} - {std}"),
                format!("-{width}σ（{window}日）"),
                BandLine::Lower,
            ),
        ]
        .into_iter()
        .filter_map(|(expression, name, line)| {
            Some(PriceLevel {
                program: self.with_expression(&expression)?,
                name,
                band: Some(line),
            })
        })
        .collect()
    }

    /// The lines to draw for the expression, in the order written: each outermost price level,
    /// and for a Bollinger band (or a z-score of a price) all its three lines, whichever side
    /// the expression reads. A level that reads the held position has no value on a day not
    /// held, so it is left out (what it is built from is not).
    pub fn price_levels(&self) -> Vec<PriceLevel> {
        let count = self.source().ast.nodes.len();
        let mut shapes = Vec::with_capacity(count);
        for id in 0..count {
            let shape = shape_of(self, id, &shapes);
            shapes.push(shape);
        }
        let mut levels = Vec::new();
        let mut stack = vec![self.source().ast.root];
        while let Some(id) = stack.pop() {
            if let NodeKind::Call(Function::Lag, args) = &self.source().ast.nodes[id].kind
                && let Some(x) = args[0]
                && band_at(self, x, &shapes).is_some()
            {
                // Yesterday's band is the same band a day late: draw the band.
                stack.push(x);
                continue;
            }
            if !self.is_positional(id)
                && let Some(band) = band_at(self, id, &shapes)
            {
                levels.extend(self.band_levels(&band));
                continue;
            }
            if shapes[id] == Shape::Level
                && !self.is_positional(id)
                && self.node_type(id).scope == Some(Scope::Instrument)
                && self.is_price(id)
            {
                levels.push(PriceLevel {
                    program: self.rooted_at(id),
                    name: level_name(self, id),
                    band: None,
                });
                continue;
            }
            stack.extend(children(self, id).into_iter().rev());
        }
        levels
    }

    fn is_price(&self, id: NodeId) -> bool {
        matches!(&self.node_type(id).kind, Kind::Number(unit)
            if *unit == Unit::base(Base::Price) || *unit == Unit::base(Base::AdjustedPrice))
    }

    /// Whether the output is in traded prices (not split-adjusted).
    pub fn outputs_traded_price(&self) -> bool {
        matches!(&self.output_type().kind, Kind::Number(unit) if *unit == Unit::base(Base::Price))
    }

    /// The expression's text in its canonical form (the last line of [`Program::canonical`]).
    pub fn expression_text(&self) -> &str {
        self.canonical().lines().last().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::BandLine;
    use crate::check::Program;
    use crate::syntax::Mode;

    fn found(expression: &str) -> Vec<super::PriceLevel> {
        let source = format!("input primary s: equity_bar\n{expression}");
        Program::compile_shared(&source, Mode::Feature, &[])
            .unwrap()
            .price_levels()
    }

    fn names(expression: &str) -> Vec<String> {
        found(expression).into_iter().map(|l| l.name).collect()
    }

    const BAND: [&str; 3] = ["+2σ（20日）", "20日線", "-2σ（20日）"];

    #[test]
    fn a_band_draws_its_three_lines_whichever_side_is_read() {
        let (mean, std) = (
            "rolling_mean(s.adj_close, 20)",
            "rolling_std(s.adj_close, 20)",
        );
        assert_eq!(names(&format!("s.adj_close > {mean} + 2 * {std}")), BAND);
        assert_eq!(names(&format!("s.adj_low < {mean} - {std} * 2")), BAND);
        let lines = found(&format!("s.adj_close > {mean} + 2 * {std}"));
        assert_eq!(lines[0].band, Some(BandLine::Upper));
        assert_eq!(lines[1].band, Some(BandLine::Middle));
        assert_eq!(lines[2].band, Some(BandLine::Lower));
        assert_eq!(
            lines[2].program.expression_text(),
            format!("({mean} - (2 * {std}))")
        );
    }

    #[test]
    fn a_z_score_of_a_price_draws_the_band_inside_it() {
        assert_eq!(names("rolling_zscore(s.adj_close, 20) >= 2"), BAND);
        assert_eq!(names("lag(rolling_zscore(s.adj_close, 20), 1) <= 2"), BAND);
        assert!(names("rolling_zscore(pct_change(s.adj_close, 1), 20) > 2").is_empty());
    }

    #[test]
    fn a_band_of_two_windows_is_not_a_band() {
        let levels = names("s.close > rolling_mean(s.close, 20) + 2 * rolling_std(s.close, 60)");
        assert_eq!(levels.len(), 1);
    }

    #[test]
    fn yesterdays_band_is_the_band() {
        let band = "rolling_mean(s.adj_close, 20) + 2 * rolling_std(s.adj_close, 20)";
        assert_eq!(
            names(&format!("lag(s.adj_close, 1) <= lag({band}, 1)")),
            BAND
        );
    }

    #[test]
    fn a_ratio_gives_the_levels_inside_it() {
        assert_eq!(
            names("s.adj_close / rolling_max(s.adj_close, 250)"),
            ["250日高値"]
        );
        assert_eq!(
            names("rank(rolling_mean(s.adj_close, 20) / rolling_mean(s.adj_close, 60))"),
            ["20日線", "60日線"]
        );
    }

    #[test]
    fn a_lag_names_its_days() {
        assert_eq!(
            names("s.adj_close < lag(rolling_min(s.adj_close, 10), 1)"),
            ["1日前の10日安値"]
        );
    }

    #[test]
    fn widths_and_fields_are_not_levels() {
        assert!(names("rolling_std(s.adj_close, 20) > 0").is_empty());
        assert!(names("s.high - s.low").is_empty());
        assert!(names("abs(difference(s.adj_close, 1)) > 0").is_empty());
        assert!(names("s.close > lag(s.close, 1)").is_empty());
        assert!(names("s.close > s.eps").is_empty());
        assert!(names("rank(s.market_cap)").is_empty());
    }

    #[test]
    fn the_condition_of_an_event_gives_no_levels() {
        let valley = "lag(s.adj_low, 3) < lag(rolling_min(s.adj_low, 3), 4)";
        let start = "start=\"2024-01-04\"";
        assert_eq!(
            names(&format!(
                "s.adj_low < value_when({valley}, lag(s.adj_low, 3), {start})"
            )),
            ["条件の日の値"]
        );
        assert!(names(&format!("bars_since({valley}, {start}) <= 5")).is_empty());
    }

    #[test]
    fn a_rescaled_level_is_one_level_in_traded_prices() {
        let levels =
            found("s.close < lag(rolling_min(s.adj_close, 10), 1) * s.close / s.adj_close");
        assert_eq!(levels.len(), 1);
        assert!(levels[0].program.outputs_traded_price());
    }

    #[test]
    fn a_constant_times_a_level_is_a_level() {
        let levels = found("s.close > 0.93 * rolling_max(s.close, 250)");
        assert_eq!(
            levels[0].program.expression_text(),
            "(0.93 * rolling_max(s.close, 250))"
        );
    }

    #[test]
    fn a_band_keeps_the_parameters() {
        let source = "$w:20\n$k:2.5\ninput primary s: equity_bar\ns.adj_close > rolling_mean(s.adj_close, $w) + $k * rolling_std(s.adj_close, $w)";
        let program =
            Program::compile_shared(source, Mode::Feature, &[("w", crate::ParamValue::Int(10))])
                .unwrap();
        let levels = program.price_levels();
        assert_eq!(levels[0].name, "+2.5σ（$w日）");
        assert_eq!(
            levels[1].program.parameter_value("w"),
            Some(crate::ParamValue::Int(10))
        );
    }
}
