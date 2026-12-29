//! The closed function table (docs/spec/dsl.md §5): names and parameters.

/// One declared parameter. `default` is set only for optional integer parameters.
#[derive(Clone, Copy, Debug)]
pub struct Param {
    pub name: &'static str,
    pub default: Option<i64>,
}

/// The most events back that `value_when(…, nth=)` reaches.
pub const MAX_NTH: i64 = 8;

/// The most values of a shape of `knn_*` (`m`), the most bars between them (`step`), the
/// most bars ahead (`h`), the most neighbours (`k`) and the most bars back they are looked
/// for in (`lookback`): a bar costs `lookback` × `m`.
pub const KNN_MAX_M: i64 = 16;
pub const KNN_MAX_STEP: i64 = 64;
pub const KNN_MAX_H: i64 = 1_024;
pub const KNN_MAX_K: i64 = 64;
pub const KNN_MAX_LOOKBACK: i64 = 5_000;

const fn p(name: &'static str) -> Param {
    Param {
        name,
        default: None,
    }
}

const fn d(name: &'static str, default: i64) -> Param {
    Param {
        name,
        default: Some(default),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Function {
    Abs,
    Sign,
    Log,
    Sqrt,
    Clip,
    Max,
    Min,
    Random,
    Weekday,
    WeekIndex,
    MonthIndex,
    IsFinite,
    IsKnown,
    Between,
    If,
    DigitalScore,
    LinearScore,
    NormalScore,
    Lag,
    Difference,
    PctChange,
    RollingMean,
    /// 加重移動平均: 直近n観測に重み n, n-1, …, 1（新しい日ほど重い）。
    Wma,
    RollingSum,
    RollingMin,
    RollingMax,
    /// 直近n観測の中央値(偶数なら中の2つの平均)。
    RollingMedian,
    /// Arnaud Legoux の移動平均: 窓の重みがガウス形(`offset`・`sigma` は数の定数)。
    Alma,
    RollingStd,
    RollingMeanAbsDev,
    RollingZscore,
    RollingRank,
    RollingCorr,
    RollingBeta,
    RollingCorrWhen,
    RollingBetaWhen,
    Ema,
    WilderMean,
    CumulativeMax,
    CumulativeSum,
    BarsSince,
    ValueWhen,
    MinSince,
    MaxSince,
    MeanSince,
    Rci,
    Rank,
    GroupRank,
    Sum,
    Count,
    Mean,
    GroupSum,
    GroupCount,
    GroupMean,
    MonthStart,
    TopN,
    GroupTopN,
    /// The alternating swing points of a high and a low series (confirmed `k` bars late):
    /// the price, the side, the bars since and the event of the bar, and the open extreme
    /// since the last point. Read only by an expression over a series of bars.
    SwingPrice,
    SwingSide,
    SwingBars,
    SwingEvent,
    SwingOpen,
    /// The line that follows two bands of a close (`ta.supertrend`'s rule over bands given):
    /// the lower band while the close is above it, the upper one while below; and the side
    /// it is on. Read only by an expression over a series of bars.
    SupertrendLine,
    SupertrendSide,
    /// The bars of the past whose shape (the last `m` values of `s`, `step` bars apart) is
    /// nearest the bar's: the mean of what `x` did over the `h` bars after them, how many
    /// were found, and how far they are. Read only by an expression over a series of bars.
    KnnEmbed,
    KnnCount,
    KnnDistance,
}

impl Function {
    pub const ALL: [Function; 67] = [
        Function::Abs,
        Function::Sign,
        Function::Log,
        Function::Sqrt,
        Function::Clip,
        Function::Max,
        Function::Min,
        Function::Random,
        Function::Weekday,
        Function::WeekIndex,
        Function::MonthIndex,
        Function::IsFinite,
        Function::IsKnown,
        Function::Between,
        Function::If,
        Function::DigitalScore,
        Function::LinearScore,
        Function::NormalScore,
        Function::Lag,
        Function::Difference,
        Function::PctChange,
        Function::RollingMean,
        Function::Wma,
        Function::RollingSum,
        Function::RollingMin,
        Function::RollingMax,
        Function::RollingMedian,
        Function::Alma,
        Function::RollingStd,
        Function::RollingMeanAbsDev,
        Function::RollingZscore,
        Function::RollingRank,
        Function::RollingCorr,
        Function::RollingBeta,
        Function::RollingCorrWhen,
        Function::RollingBetaWhen,
        Function::Ema,
        Function::WilderMean,
        Function::CumulativeMax,
        Function::CumulativeSum,
        Function::BarsSince,
        Function::ValueWhen,
        Function::MinSince,
        Function::MaxSince,
        Function::MeanSince,
        Function::Rci,
        Function::Rank,
        Function::GroupRank,
        Function::Sum,
        Function::Count,
        Function::Mean,
        Function::GroupSum,
        Function::GroupCount,
        Function::GroupMean,
        Function::MonthStart,
        Function::TopN,
        Function::GroupTopN,
        Function::SwingPrice,
        Function::SwingSide,
        Function::SwingBars,
        Function::SwingEvent,
        Function::SwingOpen,
        Function::SupertrendLine,
        Function::SupertrendSide,
        Function::KnnEmbed,
        Function::KnnCount,
        Function::KnnDistance,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Function::Abs => "abs",
            Function::Sign => "sign",
            Function::Log => "log",
            Function::Sqrt => "sqrt",
            Function::Clip => "clip",
            Function::Max => "max",
            Function::Min => "min",
            Function::Random => "random",
            Function::Weekday => "weekday",
            Function::WeekIndex => "week_index",
            Function::MonthIndex => "month_index",
            Function::IsFinite => "is_finite",
            Function::IsKnown => "is_known",
            Function::Between => "between",
            Function::If => "if",
            Function::DigitalScore => "digital_score",
            Function::LinearScore => "linear_score",
            Function::NormalScore => "normal_score",
            Function::Lag => "lag",
            Function::Difference => "difference",
            Function::PctChange => "pct_change",
            Function::RollingMean => "rolling_mean",
            Function::Wma => "wma",
            Function::RollingSum => "rolling_sum",
            Function::RollingMin => "rolling_min",
            Function::RollingMax => "rolling_max",
            Function::RollingMedian => "rolling_median",
            Function::Alma => "alma",
            Function::RollingStd => "rolling_std",
            Function::RollingMeanAbsDev => "rolling_mean_abs_dev",
            Function::RollingZscore => "rolling_zscore",
            Function::RollingRank => "rolling_rank",
            Function::RollingCorr => "rolling_corr",
            Function::RollingBeta => "rolling_beta",
            Function::RollingCorrWhen => "rolling_corr_when",
            Function::RollingBetaWhen => "rolling_beta_when",
            Function::Ema => "ema",
            Function::WilderMean => "wilder_mean",
            Function::CumulativeMax => "cumulative_max",
            Function::CumulativeSum => "cumulative_sum",
            Function::BarsSince => "bars_since",
            Function::ValueWhen => "value_when",
            Function::MinSince => "min_since",
            Function::MaxSince => "max_since",
            Function::MeanSince => "mean_since",
            Function::Rci => "rci",
            Function::Rank => "rank",
            Function::GroupRank => "group_rank",
            Function::Sum => "sum",
            Function::Count => "count",
            Function::Mean => "mean",
            Function::GroupSum => "group_sum",
            Function::GroupCount => "group_count",
            Function::GroupMean => "group_mean",
            Function::MonthStart => "month_start",
            Function::TopN => "top_n",
            Function::GroupTopN => "group_top_n",
            Function::SwingPrice => "swing_price",
            Function::SwingSide => "swing_side",
            Function::SwingBars => "swing_bars",
            Function::SwingEvent => "swing_event",
            Function::SwingOpen => "swing_open",
            Function::SupertrendLine => "supertrend_line",
            Function::SupertrendSide => "supertrend_side",
            Function::KnnEmbed => "knn_embed",
            Function::KnnCount => "knn_count",
            Function::KnnDistance => "knn_distance",
        }
    }

    pub fn from_name(name: &str) -> Option<Function> {
        Function::ALL.into_iter().find(|f| f.name() == name)
    }

    pub fn params(self) -> &'static [Param] {
        const NONE: &[Param] = &[];
        const X: &[Param] = &[p("x")];
        const TWO: &[Param] = &[p("a"), p("b")];
        const BRANCH: &[Param] = &[p("condition"), p("then"), p("else")];
        const SEED: &[Param] = &[p("seed")];
        const BOUNDS: &[Param] = &[p("x"), p("lower"), p("upper")];
        const WINDOW: &[Param] = &[p("x"), p("window")];
        const ALMA: &[Param] = &[p("x"), p("window"), p("offset"), p("sigma")];
        const PAIR: &[Param] = &[p("x"), p("y"), p("window")];
        const PAIR_WHEN: &[Param] = &[p("condition"), p("x"), p("y"), p("window")];
        const KEYED: &[Param] = &[p("x"), p("key")];
        const TOP: &[Param] = &[p("x"), p("n")];
        const KEYED_TOP: &[Param] = &[p("x"), p("key"), p("n")];
        const NORMAL: &[Param] = &[p("x"), p("center"), p("width")];
        const SWING: &[Param] = &[p("high"), p("low"), p("k")];
        const BANDS: &[Param] = &[p("upper"), p("lower"), p("close")];
        const SWING_NTH: &[Param] = &[p("high"), p("low"), p("k"), d("n", 1)];
        const LAG: &[Param] = &[p("x"), p("periods")];
        const CHANGE: &[Param] = &[p("x"), d("periods", 1)];
        const EMA: &[Param] = &[p("x"), p("span"), p("start")];
        const WILDER: &[Param] = &[p("x"), p("period"), p("start")];
        const PREFIX: &[Param] = &[p("x"), p("start")];
        const EVENT: &[Param] = &[p("condition"), p("start")];
        const EVENT_VALUE: &[Param] = &[p("condition"), p("x"), p("start")];
        const KNN: &[Param] = &[
            p("s"),
            p("x"),
            p("m"),
            p("step"),
            p("h"),
            p("k"),
            p("lookback"),
            d("gap", 0),
        ];
        const VALUE_WHEN: &[Param] = &[p("condition"), p("x"), p("start"), d("nth", 1)];
        // `ddof` is what the sum of squares is divided short of the window by: 1 the sample
        // standard deviation (n - 1), 0 that of the population (n).
        const STD: &[Param] = &[p("x"), p("window"), d("ddof", 1)];
        match self {
            Function::Abs
            | Function::Sign
            | Function::Log
            | Function::Sqrt
            | Function::IsFinite
            | Function::IsKnown
            | Function::Rank
            | Function::Sum
            | Function::Count
            | Function::Mean
            | Function::MonthStart => X,
            Function::Clip | Function::Between | Function::DigitalScore | Function::LinearScore => {
                BOUNDS
            }
            Function::Max | Function::Min => TWO,
            Function::If => BRANCH,
            Function::Random => SEED,
            Function::Weekday | Function::WeekIndex | Function::MonthIndex => NONE,
            Function::NormalScore => NORMAL,
            Function::Lag => LAG,
            Function::Difference | Function::PctChange => CHANGE,
            Function::RollingMean
            | Function::Wma
            | Function::RollingSum
            | Function::RollingMin
            | Function::RollingMax
            | Function::RollingMedian
            | Function::RollingMeanAbsDev
            | Function::RollingZscore
            | Function::RollingRank
            | Function::Rci => WINDOW,
            Function::Alma => ALMA,
            Function::RollingStd => STD,
            Function::Ema => EMA,
            Function::WilderMean => WILDER,
            Function::RollingCorr | Function::RollingBeta => PAIR,
            Function::RollingCorrWhen | Function::RollingBetaWhen => PAIR_WHEN,
            Function::CumulativeMax | Function::CumulativeSum => PREFIX,
            Function::BarsSince => EVENT,
            Function::ValueWhen => VALUE_WHEN,
            Function::MinSince | Function::MaxSince | Function::MeanSince => EVENT_VALUE,
            Function::GroupRank
            | Function::GroupSum
            | Function::GroupCount
            | Function::GroupMean => KEYED,
            Function::TopN => TOP,
            Function::GroupTopN => KEYED_TOP,
            Function::SwingPrice | Function::SwingSide | Function::SwingBars => SWING_NTH,
            Function::SwingEvent | Function::SwingOpen => SWING,
            Function::SupertrendLine | Function::SupertrendSide => BANDS,
            Function::KnnEmbed | Function::KnnCount | Function::KnnDistance => KNN,
        }
    }

    /// Market / Group aggregations (the functions that let a Feature omit `primary`).
    pub fn is_aggregate(self) -> bool {
        matches!(
            self,
            Function::Sum
                | Function::Count
                | Function::Mean
                | Function::GroupSum
                | Function::GroupCount
                | Function::GroupMean
        )
    }

    /// Functions whose value at one instrument depends on other instruments of the day.
    pub fn is_cross_sectional(self) -> bool {
        self.is_aggregate()
            || matches!(
                self,
                Function::Rank | Function::GroupRank | Function::TopN | Function::GroupTopN
            )
    }

    /// Functions of one day's value only (no history, no other instruments): the functions
    /// that may take a held position's fields (docs/spec/strategy.md).
    pub fn is_pointwise(self) -> bool {
        matches!(
            self,
            Function::Abs
                | Function::Sign
                | Function::Log
                | Function::Sqrt
                | Function::IsFinite
                | Function::IsKnown
                | Function::Clip
                | Function::Max
                | Function::Min
                | Function::Between
                | Function::If
                | Function::DigitalScore
                | Function::LinearScore
                | Function::NormalScore
        )
    }

    /// The binary operation a two-operand pointwise function is computed as.
    pub fn binary_op(self) -> Option<crate::syntax::BinaryOp> {
        use crate::syntax::BinaryOp;
        match self {
            Function::Max => Some(BinaryOp::Max),
            Function::Min => Some(BinaryOp::Min),
            _ => None,
        }
    }

    /// The place of the `start` argument of a prefix function among its parameters.
    pub fn start_index(self) -> usize {
        match self {
            // `nth` follows `start`.
            Function::ValueWhen => 2,
            _ => self.params().len() - 1,
        }
    }

    /// The functions of the swing points of a series of bars.
    pub fn is_swing(self) -> bool {
        matches!(
            self,
            Function::SwingPrice
                | Function::SwingSide
                | Function::SwingBars
                | Function::SwingEvent
                | Function::SwingOpen
        )
    }

    /// The functions of the line that follows two bands.
    pub fn is_supertrend(self) -> bool {
        matches!(self, Function::SupertrendLine | Function::SupertrendSide)
    }

    /// The functions read only by an expression over a series of bars.
    pub fn is_of_bars(self) -> bool {
        self.is_swing() || self.is_knn() || self.is_supertrend()
    }

    /// The functions of the nearest shapes of the past of a series of bars.
    pub fn is_knn(self) -> bool {
        matches!(
            self,
            Function::KnnEmbed | Function::KnnCount | Function::KnnDistance
        )
    }

    /// Functions with an explicit `start` (prefix) argument.
    pub fn is_prefix(self) -> bool {
        matches!(
            self,
            Function::WilderMean
                | Function::Ema
                | Function::CumulativeMax
                | Function::CumulativeSum
                | Function::BarsSince
                | Function::ValueWhen
                | Function::MinSince
                | Function::MaxSince
                | Function::MeanSince
        )
    }
}
