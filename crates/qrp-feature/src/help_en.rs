//! The English of the editor's completion and Help (`GET /api/features/help?lang=en`, Issue
//! 旧番号 2242): the same texts as [`crate::help`], whose Japanese is the source. The meaning of a
//! text is its Japanese one's: a computation, a unit, a rule of when a value is unknown is not
//! changed by the words. Terms follow docs/i18n/glossary.md; the words of the language of
//! the formulas are used the same way throughout:
//!
//! - an *observation* is one day's value of an instrument (a day with no value is not one);
//!   a *full window* is one that has all its `window` observations;
//! - *unknown* is a value the formula could not give (a missing row or value, a division by
//!   zero, ...: the reasons are listed under "reasons");
//! - the *universe* is the instruments the day's market-wide functions (`rank`, `sum`, ...)
//!   look at; a *market-wide value* is the same for every instrument.
//!
//! What is not here: the argument names, the examples and the units (the symbols of the
//! formulas, the same in both languages). The functions, reasons, operators and fixed
//! `position` fields are written as exhaustive `match`es: one added without its English does
//! not build. The keywords and the fields of an interface are looked up by name, and a test
//! ([`crate::help`]'s `english` tests) fails when any has none.

use qrp_dsl::{BinaryOp, Function, PositionField, Reason};

/// The English summary of `function` (see [`crate::help`]'s `text` for the Japanese).
pub fn function_summary(function: Function) -> &'static str {
    match function {
        Function::Abs => "Absolute value",
        Function::Sign => "Sign (1 if positive, 0 if 0, -1 if negative). A number without a unit",
        Function::Log => "Natural logarithm. An input of 0 or less is DOMAIN_ERROR",
        Function::Sqrt => "Square root. A negative input is DOMAIN_ERROR",
        Function::Clip => "Limits the value to lower or more and upper or less (lower <= upper)",
        Function::Max => {
            "The larger of two values (point-wise, the same unit; unknown if either is unknown)"
        }
        Function::Min => {
            "The smaller of two values (point-wise, the same unit; unknown if either is unknown)"
        }
        Function::If => {
            "The value of then on days the condition holds and of else on days it does not (point-wise; then and else have the same unit, or both are Conditions). Unknown on days the condition is unknown. The side not chosen does not matter even if it is unknown"
        }
        Function::Random => {
            "A random number from 0 up to but not including 1. A fixed value decided only by the seed (an integer literal or a $parameter), the instrument and the day: the same in windows, on resuming and in the daily batch. A different seed is a different column"
        }
        Function::Weekday => {
            "The weekday of the decision day (Monday = 1 to Friday = 5). A market-wide value: the same for every instrument"
        }
        Function::WeekIndex => {
            "The running number of the calendar week of the decision day (weeks start on Monday; the week of 1970-01-05 is 0). A market-wide value decided by the date alone. The day the week changes is week_index() != lag(week_index(), 1)"
        }
        Function::MonthIndex => {
            "The running number of the calendar month of the decision day (1970-01 is 0). A market-wide value decided by the date alone. The day the month changes is month_index() != lag(month_index(), 1)"
        }
        Function::IsFinite => {
            "Whether the value is finite (a Condition). Unknown on days the value is unknown"
        }
        Function::IsKnown => {
            "Whether the value is known (a Condition). False on days it is unknown"
        }
        Function::Between => {
            "Whether the value is lower or more and upper or less (a Condition, both ends included)"
        }
        Function::DigitalScore => "1 inside the range (both ends included), 0 outside",
        Function::LinearScore => "(x-lower)/(upper-lower) limited to 0 to 1 (lower < upper)",
        Function::NormalScore => "exp(-0.5·((x-center)/width)²) (width > 0)",
        Function::Lag => {
            "The value periods observations ago (observations, not calendar days; days with a missing value are not counted)"
        }
        Function::Difference => "The difference from periods observations ago, x(t)-x(t-n)",
        Function::PctChange => "The rate of change from periods observations ago, x(t)/x(t-n)-1",
        Function::RollingMean => {
            "The mean of the last window observations (a full window; days with a missing value are skipped when counting)"
        }
        Function::Wma => {
            "The weighted moving average of the last window observations (newer days weigh more: the weights are window, window-1, ..., 1, divided by window(window+1)/2. A full window; days with a missing value are skipped when counting)"
        }
        Function::RollingSum => "The sum of the last window observations (a full window)",
        Function::RollingMin => "The minimum of the last window observations (a full window)",
        Function::RollingMax => "The maximum of the last window observations (a full window)",
        Function::RollingMedian => {
            "The median of the last window observations (a full window; with an even window, the mean of the middle two. Days with a missing value are skipped when counting. A window of one repeated value gives exactly that value)"
        }
        Function::Alma => {
            "The ALMA of the last window observations (Arnaud Legoux moving average. The weights of the window are Gaussian: the position offset (0 to 1) weighs most, and the larger sigma (positive) is, the narrower the peak. The weight is exp(-(i-m)²/(2s²)) with m = offset·(window-1), s = window/sigma, and i counted from 0 at the oldest. A full window. Pine's ta.alma defaults to offset 0.85 and sigma 6, which are written out here. A window of one repeated value gives exactly that value)"
        }
        Function::RollingStd => {
            "The sample standard deviation of the last window observations (ddof=1, the same as pandas; window >= 2). Writing ddof=0 gives the population standard deviation (divided by n; the same as most charting software's Bollinger Bands, and about 2.6% narrower than the sample one at 20 observations): rolling_std(x, 20, ddof=0)"
        }
        Function::RollingMeanAbsDev => {
            "The mean absolute deviation of the last window observations (the mean of the absolute differences from the window's mean. A full window. Used as the denominator of the CCI)"
        }
        Function::RollingZscore => {
            "x standardized by the mean and the sample standard deviation of the last window observations"
        }
        Function::RollingRank => {
            "The percentile rank of today's value among the last window observations (0 to 1; the average rank, the same as rank; window >= 2). Example: the days that are in the lowest 5% of the market return of the last 60 days"
        }
        Function::RollingCorr => {
            "The correlation coefficient of x and y over the last window observations (-1 to 1, window >= 2). ZERO_DENOMINATOR if the variance is 0"
        }
        Function::RollingBeta => {
            "The regression coefficient of x on y, cov(x,y)/var(y), over the last window observations (window >= 2)"
        }
        Function::RollingCorrWhen => {
            "The correlation coefficient of x and y over only the days within the last window observations on which condition is true (-1 to 1. ZERO_DENOMINATOR if fewer than 2 days are true)"
        }
        Function::RollingBetaWhen => {
            "The regression coefficient of x on y over only the days within the last window observations on which condition is true (for example, the beta on only the days the market fell. ZERO_DENOMINATOR if fewer than 2 days are true)"
        }
        Function::Ema => {
            "The exponential moving average from start (α=2/(span+1). The first span observations' mean is the initial value at the span-th observation, and after that (1-α)·previous+α·x. A different start gives slightly different values)"
        }
        Function::WilderMean => {
            "The Wilder mean with start as the first observation (a value appears from the period-th observation. A different start gives slightly different values. start=first means from the start of the data, the first day the input can be read. A date can also be written)"
        }
        Function::CumulativeMax => "The running maximum from start",
        Function::CumulativeSum => {
            "The running sum from start. cumulative_sum(c.close * 0 + 1, start=first) is the number of observations since start, and for an instrument listed after start it is the number of days since listing (J-Quants does not give the listing date, so for an instrument that existed before start it is the number from start. Put start after the beginning of the data)"
        }
        Function::BarsSince => "The number of observations since the condition was last true (Int)",
        Function::ValueWhen => {
            "The value of x on the day the condition was last true (from start; NO_EVENT if it has never been true). With nth=n (1 to 8, default 1), the value of x on the n-th most recent day it was true (NO_EVENT if it has been true fewer than n times)"
        }
        Function::MinSince => {
            "The minimum of x from the day the condition was last true up to today (both days included; no upper limit on the length of the window. From start. NO_EVENT if it has never been true. If x or the condition is unknown on any day in between (an empty value, for example), it stays unknown until the condition is true again. Days without a row are skipped, not counted)"
        }
        Function::MaxSince => {
            "The maximum of x from the day the condition was last true up to today (the same rules as min_since)"
        }
        Function::MeanSince => {
            "The mean of x from the day the condition was last true up to today (the same rules as min_since)"
        }
        Function::Rci => {
            "Rank correlation index (range -1 to 1; multiply by 100 for the usual display. window >= 2)"
        }
        Function::Rank => {
            "The percentile rank in the day's universe (0 to 1. An instrument whose x is unknown is not counted and stays unknown)"
        }
        Function::GroupRank => {
            "The percentile rank within the day's sector (0 to 1. An instrument whose x or sector is unknown is not counted)"
        }
        Function::SwingPrice => {
            "The n-th most recent value of the peaks and troughs aligned to alternate (confirmed k bars later. Only in expressions over FX bars)"
        }
        Function::SwingSide => {
            "1 if the n-th most recent point is a peak, -1 if it is a trough (only in expressions over FX bars)"
        }
        Function::SwingBars => {
            "How many bars have passed since the bar of the n-th most recent point (only in expressions over FX bars)"
        }
        Function::SwingEvent => {
            "What happened to the row of peaks and troughs on this bar (0 nothing, 1 a new point, 2 the last point replaced, 3 discarded. Only in expressions over FX bars)"
        }
        Function::SwingOpen => {
            "The provisional point after the last point (the highest value after a trough, the lowest after a peak. Only in expressions over FX bars)"
        }
        Function::SupertrendLine => {
            "A line that follows two bands: the upper band until the close crosses above it, the lower band until the close crosses below it (only in expressions over FX bars)"
        }
        Function::SupertrendSide => {
            "1 if the line is the lower band (the close is above), -1 if it is the upper band (the close is below) (only in expressions over FX bars)"
        }
        Function::KnnEmbed => {
            "For the k past bars whose shape (the last m values of s, every step bars) is nearest to the current bar: the mean rate of change of x over the following h bars (only bars whose result has come out after h bars, up to lookback bars back. Only in expressions over FX bars)"
        }
        Function::KnnCount => {
            "How many nearby past bars knn_embed found (up to k. Only in expressions over FX bars)"
        }
        Function::KnnDistance => {
            "The mean distance to the nearby past bars knn_embed found (in the unit of s. Only in expressions over FX bars)"
        }
        Function::TopN => {
            "True if x is among the n largest in the day's universe (ties by instrument code; instruments whose x is unknown are not counted)"
        }
        Function::GroupTopN => "True if x is among the n largest within the day's sector",
        Function::MonthStart => {
            "The value on the day before the first observation day of the month that contains the day (the last observation day of the previous month). The same value throughout the month"
        }
        Function::Sum => {
            "The sum over the day's universe (market-wide). Unknown if even one instrument is unknown for a reason that is not a missing value (a division by 0, for example)"
        }
        Function::Count => {
            "The number of instruments in the day's universe whose value is known (market-wide). Unknown if even one instrument is unknown for a reason that is not a missing value (a division by 0, for example)"
        }
        Function::Mean => {
            "The mean over the day's universe (market-wide). Unknown if even one instrument is unknown for a reason that is not a missing value (a division by 0, for example)"
        }
        Function::GroupSum => {
            "The sum for each sector of the day. Unknown if even one instrument is unknown for a reason that is not a missing value (a division by 0, for example)"
        }
        Function::GroupCount => {
            "The number of instruments with a known value for each sector of the day. Unknown if even one instrument is unknown for a reason that is not a missing value (a division by 0, for example)"
        }
        Function::GroupMean => {
            "The mean for each sector of the day. Unknown if even one instrument is unknown for a reason that is not a missing value (a division by 0, for example)"
        }
    }
}

/// What an operator written with a symbol does.
pub fn operator_text(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Or => {
            "Or. True if either is true (even if one is unknown, it is true if the other is true)"
        }
        BinaryOp::And => {
            "And. True if both are true (even if one is unknown, it is not true if the other is not true)"
        }
        BinaryOp::Lt => "Less than",
        BinaryOp::Le => "Less than or equal to",
        BinaryOp::Gt => "Greater than",
        BinaryOp::Ge => "Greater than or equal to",
        BinaryOp::Eq => "Equal to",
        BinaryOp::Ne => "Not equal to",
        BinaryOp::Add => "Add (the same unit on both sides)",
        BinaryOp::Sub => "Subtract (the same unit on both sides)",
        BinaryOp::Mul => {
            "Multiply (the units combine. A condition times a number is that number on days it holds and 0 on days it does not)"
        }
        BinaryOp::Div => "Divide (the units combine. Dividing by 0 gives ZERO_DENOMINATOR)",
        // Calls, not symbols: they are in the function table.
        BinaryOp::Max | BinaryOp::Min => "",
    }
}

/// The unary operators' texts, in the order of the Japanese ones: `-` and `!`.
pub const NEGATE: &str = "Negates the sign (-x)";
pub const NOT: &str =
    "Negates a condition. Wrap a comparison in parentheses when negating it (!(a > b))";

/// What a reason says, in the words of the screen.
pub fn reason_text(reason: Reason) -> &'static str {
    match reason {
        Reason::MissingRow => "There is no row for that day",
        Reason::MissingValue => "There is a row but no value",
        Reason::IncompleteWindow => {
            "Not enough days for the window yet (just after listing, for example)"
        }
        Reason::IncompletePrefix => {
            "Before the starting point, or the first value of a recursive computation does not exist yet"
        }
        Reason::NoEvent => {
            "In bars_since, value_when, min_since, max_since and mean_since: the day the condition is first true has not come yet"
        }
        Reason::NonFiniteResult => "The result of the computation was not a finite number",
        Reason::ZeroDenominator => "Divided by 0",
        Reason::ZeroStandardDeviation => "The standard deviation is 0",
        Reason::DomainError => {
            "Outside the domain (a value of 0 or less was given to log, for example)"
        }
        Reason::UnknownGroupKey => "The sector is unknown",
        Reason::EmptyAverageMembership => "There is not even one instrument to aggregate",
        Reason::OutsidePrimaryMembership => {
            "The instrument is not in that day's set of target instruments"
        }
        Reason::FilteredOut => "Excluded from the output",
        Reason::MissingFreshRow => {
            "The row to read of a provider's series is older than the import line's max_age (this is different from there being no row. `alias._age` reads how old it is)"
        }
    }
}

/// The label of a fixed field of `position`.
pub fn position_label(field: PositionField) -> Option<&'static str> {
    Some(match field {
        PositionField::BarsHeld => "Business days since the first fill (the day of the fill is 0)",
        PositionField::EntryPrice => "Average fill price (including slippage, without commission)",
        PositionField::FirstEntryPrice => "The price of the first fill",
        PositionField::HighSinceEntry => {
            "The highest of the daily highs from the first fill to the decision day"
        }
        PositionField::LowSinceEntry => {
            "The lowest of the daily lows from the first fill to the decision day"
        }
        PositionField::CloseHighSinceEntry => {
            "The highest close from the first fill to the decision day"
        }
        PositionField::Lots => "Lots held (shares ÷ trading unit, rounded down)",
        PositionField::Stage => "0 before the first stage of a two-stage Exit has filled, 1 after",
        PositionField::Snapshot(_) | PositionField::Track(_) => return None,
    })
}

/// The detail of a keyword the grammar reserves.
pub fn keyword_detail(name: &str) -> Option<&'static str> {
    Some(match name {
        "input" | "import" => "Declares the data to use",
        "snapshot" => "Keeps the value at the decision time of the buy day for the whole holding",
        "track" => "Keeps the maximum or minimum during the holding",
        "when" => "Updates only on days the condition is true",
        "primary" => "The main data that decides the universe (after input / import)",
        "as" => "Gives the data of an import line an alias",
        "first" => "From the start of the data (start=first)",
        "true" => "True",
        "false" => "False",
        _ => return None,
    })
}

/// The label of an interface (`interface_id`).
pub fn interface_label(interface_id: &str) -> Option<&'static str> {
    Some(match interface_id {
        "equity_bar" => "Japanese stocks, daily bars",
        "sector33" => "TSE 33 sectors",
        "usdjpy" => {
            "USD/JPY (Bank of Japan, Tokyo 17:00. The value of 2 business days earlier; one for the whole market)"
        }
        _ => return None,
    })
}

/// The label of a field of an interface.
pub fn field_label(interface_id: &str, name: &str) -> Option<&'static str> {
    Some(match (interface_id, name) {
        ("sector33", "value") => "Sector key",
        ("usdjpy", "rate") => "Yen per 1 US dollar",
        ("equity_bar", name) => return equity_bar_field(name),
        _ => return None,
    })
}

fn equity_bar_field(name: &str) -> Option<&'static str> {
    Some(match name {
        "open" => "Open",
        "high" => "High",
        "low" => "Low",
        "close" => "Close",
        "volume" => "Volume",
        "adj_open" => "Open adjusted for splits",
        "adj_high" => "High adjusted for splits",
        "adj_low" => "Low adjusted for splits",
        "adj_close" => "Close adjusted for splits",
        "adj_volume" => "Volume adjusted for splits",
        "turnover" => "Trading value (yen)",
        "market_cap" => "Market capitalization (yen, excluding treasury shares)",
        "adjustment_factor" => "Split adjustment factor",
        "topix100" => "Equivalent to TOPIX100 (the scale category is Core30 or Large70)",
        "loanable" => {
            "Issue selected for loan margin trading (can be sold short in standardized margin trading. The loan margin classification is 貸借)"
        }
        "market_code" => {
            "The code of the market segment (0111 Prime is 111, Standard 112, Growth 113. Before the reorganization of 2022-04, the code of the old segment)"
        }
        "disclosed" => {
            "The day an earnings release or a forecast revision became usable (a disclosure after the close, or one without a time, counts from the next business day)"
        }
        "sales" => {
            "Net sales of the latest earnings (yen, cumulative from the start of the fiscal year)"
        }
        "op" => "Operating profit of the latest earnings (yen, cumulative)",
        "np" => "Net profit of the latest earnings (yen, cumulative)",
        "eps" => "EPS of the latest earnings (yen, not adjusted for splits)",
        "sales_yoy" => "Year-on-year change of net sales (0.1 = +10%)",
        "op_yoy" => "Year-on-year change of operating profit",
        "np_yoy" => "Year-on-year change of net profit",
        "op_vs_forecast" => {
            "The difference of the full-year operating profit from the company's forecast just before"
        }
        "np_vs_forecast" => {
            "The difference of the full-year net profit from the company's forecast just before"
        }
        "f_sales" => "Net sales in the company's latest forecast (yen, full year)",
        "f_op" => "Operating profit in the company's latest forecast (yen, full year)",
        "f_np" => "Net profit in the company's latest forecast (yen, full year)",
        "f_eps" => "EPS in the company's latest forecast (yen)",
        "f_op_rev" => {
            "Revision rate of the operating profit in the company's forecast (against the previous forecast for the same period)"
        }
        "f_np_rev" => "Revision rate of the net profit in the company's forecast",
        "eq" => {
            "Equity (自己資本) published in the latest earnings release (yen. J-Quants `ShEq`, which is not the net assets `Eq`. It pairs with total assets and is taken from the latest release that states either the equity or the total assets. A release that states neither leaves it as it was. A release that states only the total assets leaves it unknown)"
        }
        "ta" => {
            "Total assets of the latest earnings release (yen. The value of the same release as equity, unknown if that release does not state it)"
        }
        "bps" => {
            "The latest stated net assets per share (book value per share, yen, not adjusted for splits. Pair it with the unadjusted `close`)"
        }
        "roe" => {
            "ROE of the latest full-year earnings (net profit ÷ the period-end equity of the same release. Not the average over the period. 0.1 = 10%. Companies with very small equity give outliers)"
        }
        "div" => {
            "The latest stated actual (reported) annual dividend (yen per share, not adjusted for splits. Pair it with the unadjusted `close`)"
        }
        "f_div" => {
            "The annual dividend in the company's latest forecast (yen per share, not adjusted for splits. Pair it with the unadjusted `close`)"
        }
        "cfo" => {
            "Cash flow from operating activities of the latest full-year earnings (yen, full year. It does not change with quarterly releases. Unknown if the release does not state it)"
        }
        "cfi" => {
            "Cash flow from investing activities of the latest full-year earnings (yen, full year. Negative if more was spent)"
        }
        "cff" => {
            "Cash flow from financing activities of the latest full-year earnings (yen, full year)"
        }
        "cash_eq" => "Cash and cash equivalents at the end of the latest full-year earnings (yen)",
        "accounting_standard" => {
            "The accounting standard of the latest earnings release (1=JP, 2=US, 3=JMIS, 4=IFRS, 5=Foreign, 6=REIT. Unknown if the type of document does not say)"
        }
        "consolidated" => {
            "1 if the latest earnings release is consolidated, 0 if non-consolidated (unknown if the type of document does not say)"
        }
        "restated" => {
            "How many earnings releases for the same period and the same fiscal period end followed the first one (0 = still the first. The number of corrections)"
        }
        "earnings_in" => {
            "Days until the next earnings announcement date (calendar days. Of the dates published by the decision time of the day, the nearest one from today on. 0 if today is the date. Unknown if the date is unknown or undecided)"
        }
        "earnings_in_sessions" => {
            "Business days until the next earnings announcement date (the same date as `earnings_in`. 0 if today is the date; if the date is a non-business day, the number to the next business day. Holidays are counted by the rules for weekends, public holidays and the year-end and New Year. Unknown if the date is unknown or undecided)"
        }
        "earnings_in_1q" => {
            "Days until the 1Q (first quarter) earnings announcement date (calendar days. 0 if today is the date. Unknown if that quarter's date is unknown, undecided or past)"
        }
        "earnings_in_2q" => {
            "Days until the 2Q (second quarter) earnings announcement date (calendar days. The same as `earnings_in_1q`)"
        }
        "earnings_in_3q" => {
            "Days until the 3Q (third quarter) earnings announcement date (calendar days. The same as `earnings_in_1q`)"
        }
        "earnings_in_fy" => {
            "Days until the full-year earnings announcement date (calendar days. The same as `earnings_in_1q`)"
        }
        "next_period" => {
            "Which quarter the next earnings announcement is (the nearest date from today on, the one `earnings_in` counts). 1, 2 and 3 are 1Q to 3Q, 4 is the full year. If two fall on the same day, the earlier one. Unknown if the date is unknown"
        }
        "last_period" => {
            "Which quarter the latest published earnings are. 1, 2 and 3 are 1Q to 3Q, 4 is the full year. Unknown if there are no earnings yet"
        }
        "margin_short"
        | "margin_long"
        | "margin_short_negotiable"
        | "margin_long_negotiable"
        | "margin_short_standardized"
        | "margin_long_standardized" => return margin_balance(name),
        "margin_short_value"
        | "margin_long_value"
        | "margin_short_negotiable_value"
        | "margin_long_negotiable_value"
        | "margin_short_standardized_value"
        | "margin_long_standardized_value" => return margin_value(name),
        "margin_age" => {
            "How many days ago the margin balance being read is from (calendar days from the balance's date [the application date] to the day)"
        }
        _ => return alert_and_later(name),
    })
}

fn margin_balance(name: &str) -> Option<&'static str> {
    Some(match name {
        "margin_short" => {
            "Margin trading short balance (total, shares, not adjusted for splits. The latest balance published up to the previous business day. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_long" => {
            "Margin trading long balance (total, shares, not adjusted for splits. The latest balance published up to the previous business day. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_short_negotiable" => {
            "Margin trading short balance (negotiable margin [一般信用], shares, not adjusted for splits. The latest balance published up to the previous business day. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_long_negotiable" => {
            "Margin trading long balance (negotiable margin [一般信用], shares, not adjusted for splits. The latest balance published up to the previous business day. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_short_standardized" => {
            "Margin trading short balance (standardized margin [制度信用], shares, not adjusted for splits. The latest balance published up to the previous business day. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_long_standardized" => {
            "Margin trading long balance (standardized margin [制度信用], shares, not adjusted for splits. The latest balance published up to the previous business day. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        _ => return None,
    })
}

fn margin_value(name: &str) -> Option<&'static str> {
    Some(match name {
        "margin_short_value" => {
            "Margin trading short balance (total, yen. The latest balance published up to the previous business day. Only for days the source gives an amount, unknown if there is none. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_long_value" => {
            "Margin trading long balance (total, yen. The latest balance published up to the previous business day. Only for days the source gives an amount, unknown if there is none. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_short_negotiable_value" => {
            "Margin trading short balance (negotiable margin [一般信用], yen. The latest balance published up to the previous business day. Only for days the source gives an amount, unknown if there is none. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_long_negotiable_value" => {
            "Margin trading long balance (negotiable margin [一般信用], yen. The latest balance published up to the previous business day. Only for days the source gives an amount, unknown if there is none. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_short_standardized_value" => {
            "Margin trading short balance (standardized margin [制度信用], yen. The latest balance published up to the previous business day. Only for days the source gives an amount, unknown if there is none. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "margin_long_standardized_value" => {
            "Margin trading long balance (standardized margin [制度信用], yen. The latest balance published up to the previous business day. Only for days the source gives an amount, unknown if there is none. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        _ => return None,
    })
}

/// The daily-published balances and the fields after them. In the Japanese, "読む行は alert_short
/// と同じ" is said at the end of each; here it is "(the row read is the same as alert_short's)".
fn alert_and_later(name: &str) -> Option<&'static str> {
    Some(match name {
        "alert_short" => {
            "Daily-published short balance (total, shares, not adjusted for splits). The latest row published up to the previous business day. The last row keeps being read after publication ends, so check how old it is with alert_age. Only what was ingested with J-Quants Standard or above. Unknown if there is none"
        }
        "alert_short_change" => {
            "Change of the daily-published short balance from the previous day (shares. Unknown if nothing was published on the previous day) (the row read is the same as alert_short's)"
        }
        "alert_short_ratio" => {
            "The daily-published short balance as a ratio of the shares listed (%) (the row read is the same as alert_short's)"
        }
        "alert_long" => {
            "Daily-published long balance (total, shares, not adjusted for splits) (the row read is the same as alert_short's)"
        }
        "alert_long_change" => {
            "Change of the daily-published long balance from the previous day (shares. Unknown if nothing was published on the previous day) (the row read is the same as alert_short's)"
        }
        "alert_long_ratio" => {
            "The daily-published long balance as a ratio of the shares listed (%) (the row read is the same as alert_short's)"
        }
        "alert_short_long_ratio" => {
            "The daily-published ratio of short to long balances (%, the source's value as it is) (the row read is the same as alert_short's)"
        }
        "alert_short_negotiable" => {
            "Daily-published short balance (negotiable margin [一般信用], shares) (the row read is the same as alert_short's)"
        }
        "alert_short_negotiable_change" => {
            "Change of the daily-published short balance (negotiable margin) from the previous day (shares) (the row read is the same as alert_short's)"
        }
        "alert_short_standardized" => {
            "Daily-published short balance (standardized margin [制度信用], shares) (the row read is the same as alert_short's)"
        }
        "alert_short_standardized_change" => {
            "Change of the daily-published short balance (standardized margin) from the previous day (shares) (the row read is the same as alert_short's)"
        }
        "alert_long_negotiable" => {
            "Daily-published long balance (negotiable margin [一般信用], shares) (the row read is the same as alert_short's)"
        }
        "alert_long_negotiable_change" => {
            "Change of the daily-published long balance (negotiable margin) from the previous day (shares) (the row read is the same as alert_short's)"
        }
        "alert_long_standardized" => {
            "Daily-published long balance (standardized margin [制度信用], shares) (the row read is the same as alert_short's)"
        }
        "alert_long_standardized_change" => {
            "Change of the daily-published long balance (standardized margin) from the previous day (shares) (the row read is the same as alert_short's)"
        }
        "alert_restricted" => {
            "The reasons for publication of the daily-published row being read include \"the TSE's regulatory measures on margin trading\" (the row read is the same as alert_short's. Unknown if there is no row)"
        }
        "alert_daily_publication" => {
            "The reasons for publication of the daily-published row being read include \"issue subject to daily publication\" (日々公表銘柄) (the row read is the same as alert_short's. Unknown if there is no row)"
        }
        "alert_monitoring" => {
            "The reasons for publication of the daily-published row being read include \"securities on special alert\" (特別注意銘柄) (the row read is the same as alert_short's. Unknown if there is no row)"
        }
        "alert_restricted_by_jsf" => {
            "The reasons for publication of the daily-published row being read include \"JSF's restriction on stock-lending applications\" (日証金の貸株申込制限) (the row read is the same as alert_short's. Unknown if there is no row)"
        }
        "alert_precaution_by_jsf" => {
            "The reasons for publication of the daily-published row being read include \"JSF's caution on stock lending\" (日証金の貸株注意喚起) (the row read is the same as alert_short's. Unknown if there is no row)"
        }
        "alert_unclear" => {
            "The reasons for publication of the daily-published row being read include \"caution because of unclear information, etc.\" (the row read is the same as alert_short's. Unknown if there is no row)"
        }
        "alert_regulation" => {
            "The TSE regulation category of the daily-published row being read (002 daily publication is 2, 003 to 006 are regulation stages 1 to 4, 101 is regulation lifted, 102 is supervision [監理]. Unknown if not stated)"
        }
        "alert_age" => {
            "How many days ago the balance of the daily-published row being read is from (calendar days from the balance's date [the application date] to the day)"
        }
        "short_pos_ratio" => {
            "The total balance ratio of short-selling position reports (a decimal ratio to the shares issued. 0.012 is 1.2%). Of the reports published up to the previous business day, the last one published by each reporter is added if it is 0.5% or more. Balances under 0.5% are not published, so they are not included. Unknown if the instrument has no report at all. Only what was ingested with J-Quants Standard or above"
        }
        "short_pos_shares" => {
            "The total number of shares of the balances in short-selling position reports (the reports counted are the same as for short_pos_ratio. Not adjusted for splits. Unknown if any report does not state the number of shares)"
        }
        "short_pos_holders" => {
            "The number of reporters whose short-selling position is published as 0.5% or more (the reports counted are the same as for short_pos_ratio. The same reporter with a different fund is counted separately)"
        }
        "short_pos_age" => {
            "Calendar days since the day the instrument's short-selling position report was last published"
        }
        "topix_open" => {
            "TOPIX open of the day (an index value. Unknown if there is no bar for the day)"
        }
        "topix_high" => {
            "TOPIX high of the day (an index value. Unknown if there is no bar for the day)"
        }
        "topix_low" => {
            "TOPIX low of the day (an index value. Unknown if there is no bar for the day)"
        }
        "topix_close" => {
            "TOPIX close of the day (an index value. Unknown if there is no bar for the day)"
        }
        "sector_index_open" => {
            "Open of the day of the instrument's TSE 33-sector index (an index value. The sector is the classification valid on that day. Only what was ingested with J-Quants Standard or above. Unknown if there is no bar for the day)"
        }
        "sector_index_high" => {
            "High of the day of the instrument's TSE 33-sector index (an index value. The sector is the classification valid on that day. Only what was ingested with J-Quants Standard or above. Unknown if there is no bar for the day)"
        }
        "sector_index_low" => {
            "Low of the day of the instrument's TSE 33-sector index (an index value. The sector is the classification valid on that day. Only what was ingested with J-Quants Standard or above. Unknown if there is no bar for the day)"
        }
        "sector_index_close" => {
            "Close of the day of the instrument's TSE 33-sector index (an index value. The sector is the classification valid on that day. Only what was ingested with J-Quants Standard or above. Unknown if there is no bar for the day)"
        }
        "sector_code" => {
            "The code of the TSE 33 sectors (the classification valid on that day. 3700 is Transportation Equipment)"
        }
        "sector_sell_ex_short" => {
            "Trading value of sales that are not short sales in the instrument's own sector (of the TSE 33 sectors) (yen. The latest day published up to the previous business day. Only what was ingested with J-Quants Standard or above. Unknown if there is none)"
        }
        "sector_short_restricted" => {
            "Trading value of short sales with price restrictions in the instrument's own sector (of the TSE 33 sectors) (yen. The same day as `sector_sell_ex_short`)"
        }
        "sector_short_other" => {
            "Trading value of short sales without price restrictions in the instrument's own sector (of the TSE 33 sectors) (yen. The same day as `sector_sell_ex_short`)"
        }
        "sector_short_age" => {
            "How many days ago the sector short-selling data being read is from (calendar days to the day)"
        }
        _ => return None,
    })
}
