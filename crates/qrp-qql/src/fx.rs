//! `fx_bars` (docs/spec/qql.md §2.9): the bars of a currency pair read as one of the frames
//! made of its 1-minute bars, over a period, with the facts of each bar's time in Japan (the
//! weekday, a 5/10 day, the month's last weekday) and filters on them. It reads; it decides
//! nothing.

use qrp_data::{
    CRYPTO_SYMBOLS, Date, FX_MINUTE_MICROS, FX_REAL_PAIRS, FxBars, FxClock, FxFrame, View,
    fx_clock, fx_pip_size,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;

pub const DEFAULT_LIMIT: usize = 100;
pub const MAX_LIMIT: usize = 5_000;
/// Where a day begins when the query does not say: 06:00 in Japan.
pub const DEFAULT_DAY_START: &str = "06:00";

const SECOND: i64 = 1_000_000;
const DAY: i64 = 86_400 * SECOND;
const JST: i64 = 9 * 3600 * SECOND;

/// The source and the pair an asset name stands for: `gmo.fx.usdjpy.m1` is `USD_JPY`. The
/// 1-minute bars the Data Plane holds are those of the one source that fills them.
pub fn pair_of(asset: &str) -> Option<&'static str> {
    let name = asset.strip_prefix("gmo.fx.")?.strip_suffix(".m1")?;
    FX_REAL_PAIRS
        .into_iter()
        .find(|pair| pair.replace('_', "").to_ascii_lowercase() == name)
}

/// The asset name of the made-up pair (`qrp_data::FX_SYNTHETIC_PAIR`): no source of a real
/// market fills its bars, so it does not bear one's name.
pub const MADE_UP_ASSET: &str = "synth.fx.xtsjpy.m1";

/// The made-up pair, of its asset name ([`MADE_UP_ASSET`]). Its bars are of the same shape
/// as a real pair's (a BID and an ASK, every frame) and lie in a Data Plane of their own:
/// the caller decides whether a query may name it and which view it is run over.
pub fn made_up_pair_of(asset: &str) -> Option<&'static str> {
    (asset == MADE_UP_ASSET).then_some(qrp_data::FX_SYNTHETIC_PAIR)
}

/// The asset name of a pair ([`pair_of`], [`made_up_pair_of`]).
pub fn asset_of(pair: &str) -> String {
    if pair == qrp_data::FX_SYNTHETIC_PAIR {
        return MADE_UP_ASSET.to_owned();
    }
    format!("gmo.fx.{}.m1", pair.replace('_', "").to_ascii_lowercase())
}

/// Where the bars of a pair come from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Source {
    /// The 1-minute bars of the Data Plane (GMOコイン): a BID and an ASK, every frame.
    Gmo,
    /// The ECB's euro reference rates kept beside the Data Plane ([`qrp_data::FxReference`]):
    /// one value a day and no BID or ASK. A pair is the ratio of two rates; a bar's open,
    /// high, low and close are that one value, with the BID and the ASK set `spread_pips`
    /// apart around it. Daily bars only.
    Ecb { spread_pips: f64 },
    /// The 1-minute bars of a crypto asset of the Data Plane (`crypto_bar_m1`, GMOコイン):
    /// the prices of the trades and no BID or ASK. Each minute's BID and ASK are set around
    /// its trade prices, `spread_bps` of the price apart; every frame.
    Crypto { spread_bps: f64 },
}

/// The symbol of an asset of the crypto bars: `gmo.crypto.btcjpy.m1` is `BTC_JPY`.
pub fn crypto_symbol_of(asset: &str) -> Option<&'static str> {
    let name = asset.strip_prefix("gmo.crypto.")?.strip_suffix(".m1")?;
    CRYPTO_SYMBOLS
        .into_iter()
        .find(|symbol| symbol.replace('_', "").to_ascii_lowercase() == name)
}

/// The pair or the crypto symbol of an asset of 1-minute bars ([`pair_of`],
/// [`crypto_symbol_of`]).
pub(crate) fn minute_pair_of(asset: &str) -> Option<&'static str> {
    pair_of(asset).or_else(|| crypto_symbol_of(asset))
}

/// The asset name of a pair or a crypto symbol of 1-minute bars ([`minute_pair_of`]).
pub(crate) fn minute_asset_of(pair: &str) -> String {
    if CRYPTO_SYMBOLS.contains(&pair) {
        crypto_asset_of(pair)
    } else {
        asset_of(pair)
    }
}

/// The asset name of a crypto symbol ([`crypto_symbol_of`]).
pub fn crypto_asset_of(symbol: &str) -> String {
    format!(
        "gmo.crypto.{}.m1",
        symbol.replace('_', "").to_ascii_lowercase()
    )
}

/// What a width of 1 is in the price of `pair` read from `source`: a pip of a currency
/// pair; of a crypto asset, 1 of the quote currency (a yen), since a pip is the currency
/// market's own unit.
pub(crate) fn pip_of(source: Source, pair: &str) -> f64 {
    match source {
        Source::Gmo | Source::Ecb { .. } => fx_pip_size(pair),
        Source::Crypto { .. } => 1.0,
    }
}

/// The pair of an asset of the ECB's reference rates: `ecb.fx.usdjpy.d1` is `USD_JPY`.
pub fn reference_pair_of(asset: &str) -> Option<&'static str> {
    let name = asset.strip_prefix("ecb.fx.")?.strip_suffix(".d1")?;
    FX_REAL_PAIRS
        .into_iter()
        .find(|pair| pair.replace('_', "").to_ascii_lowercase() == name)
}

/// The asset name of a pair read from `source`.
pub(crate) fn asset_from(source: Source, pair: &str) -> String {
    match source {
        Source::Gmo => asset_of(pair),
        Source::Ecb { .. } => format!("ecb.fx.{}.d1", pair.replace('_', "").to_ascii_lowercase()),
        Source::Crypto { .. } => crypto_asset_of(pair),
    }
}

/// The instant the ECB's rates of `date` are set at: 14:10 of central European time (an
/// hour ahead of UTC, two from the last Sunday of March to the last Sunday of October; the
/// clock changes on a Sunday, a day without rates).
fn reference_instant(date: Date) -> i64 {
    let (year, _, _) = date.ymd();
    let last_sunday = |month: u32| {
        let next = Date::from_ymd(year, month + 1, 1).map_or(0, |d| d.0);
        // 1970-01-01 was a Thursday: day 3 was a Sunday.
        next - 7 + (3 - (next - 7)).rem_euclid(7)
    };
    let summer = (last_sunday(3)..last_sunday(10)).contains(&date.0);
    i64::from(date.0) * DAY + (if summer { 12 } else { 13 }) * 3600 * SECOND + 10 * 60 * SECOND
}

/// The daily bars of `pair` made of the ECB's reference rates that begin in `from..to` and
/// before `until`, read as the rates were known on the day of `until` (UTC): each bar
/// begins when its value is set, and its BID and ASK are `spread_pips` apart around it.
fn reference_bars(
    view: &View,
    pair: &str,
    spread_pips: f64,
    (from, to): (i64, i64),
    until: i64,
) -> FxBars {
    let mut bars = FxBars::default();
    let (Ok(reference), Some((base, quote))) = (view.fx_reference(), pair.split_once('_')) else {
        return bars;
    };
    let day = if until == i64::MAX {
        Date(i32::MAX)
    } else {
        Date(until.div_euclid(DAY) as i32)
    };
    let half = spread_pips * fx_pip_size(pair) / 2.0;
    for (date, rate) in reference.pair(base, quote, day) {
        let open_time = reference_instant(date);
        if open_time < from || open_time >= to || open_time >= until {
            continue;
        }
        bars.open_times.push(open_time);
        for value in 0..4 {
            bars.bid[value].push(rate - half);
            bars.ask[value].push(rate + half);
        }
        bars.minutes.push(1);
    }
    bars
}

/// The bars of `frame` of `pair` that begin in `from..to`, of `source`: the Data Plane's
/// with the live minutes of `live` after them ([`View::fx_bars_with_tail_until`]), or the
/// daily bars of the ECB's reference rates (no bar of another frame, and nothing live).
pub(crate) fn source_bars(
    view: &View,
    source: Source,
    (pair, frame): (&str, FxFrame),
    (from, to): (i64, i64),
    day_start: i64,
    live: qrp_data::FxTail<'_>,
) -> FxBars {
    match source {
        Source::Gmo => view.fx_bars_with_tail_until(pair, frame, from, to, day_start, live),
        Source::Ecb { spread_pips } if frame == FxFrame::D1 => {
            reference_bars(view, pair, spread_pips, (from, to), live.until)
        }
        Source::Ecb { .. } => FxBars::default(),
        // Nothing live is added: the minutes are the Data Plane's, up to `until`.
        Source::Crypto { spread_bps } => view.crypto_bars_as_quotes(
            pair,
            frame,
            (from, to.min(live.until)),
            day_start,
            spread_bps / 10_000.0,
        ),
    }
}

/// What a result says of bars that are not the Data Plane's; `None` for those.
pub(crate) fn source_note(source: Source) -> Option<String> {
    match source {
        Source::Gmo => None,
        Source::Ecb { spread_pips } => Some(format!(
            "足は ECB のユーロ参照レート（series/fx_ref_ecb.csv。出典 ECB, euro foreign exchange reference rates）から作った日足です。1日に1つの値（中央ヨーロッパ時間 14:10 頃に決まる値）で、ペアの値は、相手通貨の対ユーロの値 ÷ 基準通貨の対ユーロの値です（USD/JPY は 円の値 ÷ ドルの値。ユーロが基準のペアは相手通貨の値そのまま。ユーロを含まないペアも、同じ時刻の2つの値の比から作ります。加工した値で、その値で取引できたわけではありません）。始値・高値・安値・終値は同じ値（minutes は 1）、BID と ASK はその上下に spread_pips（{spread_pips}）の半分ずつ離した仮定の値です。足の中の動きは分からないので、損切り・利確は、次の参照レートが水準を越えていたときにその参照レート（の BID・ASK）で約定し、指値は越えていたときに指値の値で約定します（日中に届いて戻った動きは見えず、越えた日のうちのいつ・いくらで届いたかも分かりません）。土日と TARGET の休業日は足がありません（known-limits K32）"
        )),
        Source::Crypto { spread_bps } => Some(format!(
            "足は暗号資産の1分足（crypto_bar_m1。約定の値の四本値）から作りました。取得元は BID と ASK を出さないので、BID と ASK は約定の値の上下に spread_bps（{spread_bps}。値に対する割合、1 bps = 0.01%）の半分ずつ離した仮定の値です（その値で取引できたわけではありません）。結果の pips の欄は相手通貨の差（1 が 1円）です（pip は為替の単位なので使わず、pip_size は 1）。約定の無かった分は足がありません（known-limits K34）"
        )),
    }
}

/// Whether a query reads the currency bars (a kind beginning `fx_`) or a value made of them
/// (an `fx_session` input among its `inputs`): what the Service keeps from the callers the
/// source's terms do not cover.
pub fn is_fx(query: &Value) -> bool {
    query["kind"]
        .as_str()
        .is_some_and(|kind| kind.starts_with("fx_"))
        || query["inputs"]
            .as_str()
            .is_some_and(|inputs| inputs.contains("fx_session"))
}

/// The filters on a bar's time in Japan; a bar passes when it passes each one given.
#[derive(Clone, PartialEq, Debug, Default)]
struct Filter {
    /// 1 (Monday) ..= 7 (Sunday).
    weekdays: Option<Vec<u8>>,
    /// Minutes of the day `from..to` the bar begins in; `from > to` goes over midnight.
    time: Option<(u32, u32)>,
    gotobi: Option<bool>,
    month_end: Option<bool>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct FxBarsQuery {
    pub id: String,
    pub canonical: Value,
    source: Source,
    pair: &'static str,
    frame: FxFrame,
    from: i64,
    to: i64,
    /// Microseconds after 00:00 UTC.
    day_start: i64,
    filter: Filter,
    limit: usize,
    newest_first: bool,
}

pub(crate) fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

/// `HH:MM` as minutes of the day.
pub(crate) fn minute_of_day(text: &str) -> Option<u32> {
    let (hour, minute) = text.split_once(':')?;
    if hour.len() != 2 || minute.len() != 2 {
        return None;
    }
    let (hour, minute): (u32, u32) = (hour.parse().ok()?, minute.parse().ok()?);
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// An instant as UTC microseconds: `YYYY-MM-DD` (00:00 in Japan), or `YYYY-MM-DDTHH:MM` with
/// an optional `:00` and an optional `Z` or `+HH:MM` / `-HH:MM` (Japan's time when left out).
/// To the minute: the canonical form of a query writes its instants to the minute
/// ([`jst_text`]), so one with seconds would be another period under the id of the minute's.
pub fn instant(text: &str) -> Option<i64> {
    let (day, rest) = match text.split_once('T') {
        Some((day, rest)) => (day, Some(rest)),
        None => (text, None),
    };
    let day = i64::from(Date::parse(day)?.0) * DAY;
    let Some(rest) = rest else {
        return Some(day - JST);
    };
    let (clock, offset) = if let Some(clock) = rest.strip_suffix('Z') {
        (clock, 0)
    } else if let Some(at) = rest.rfind(['+', '-']) {
        let minutes = i64::from(minute_of_day(&rest[at + 1..])?) * 60 * SECOND;
        (
            &rest[..at],
            if rest.as_bytes()[at] == b'+' {
                minutes
            } else {
                -minutes
            },
        )
    } else {
        (rest, JST)
    };
    let (minutes, seconds) = match clock.len() {
        5 => (minute_of_day(clock)?, 0),
        8 if clock.as_bytes()[5] == b':' => {
            let seconds: i64 = clock[6..].parse().ok()?;
            (minute_of_day(&clock[..5])?, (seconds == 0).then_some(0)?)
        }
        _ => return None,
    };
    Some(day + i64::from(minutes) * 60 * SECOND + seconds * SECOND - offset)
}

/// A day (days since 1970-01-01) as `2026-11-24`.
/// The first day (in Japan) that begins at or after the instant `at`, and how many days
/// there are from it to the instant `to` (the day `to` is in is not counted unless begun).
pub(crate) fn days_from(at: i64, to: i64) -> (String, i64) {
    let day = (at + JST + DAY - 1).div_euclid(DAY);
    let left = (to + JST).div_euclid(DAY) - day;
    (day_text(day as i32), left.max(0))
}

pub(crate) fn day_text(day: i32) -> String {
    Date(day).to_string()
}

/// An instant as Japan's time, to the minute: `2026-11-24T05:05+09:00`.
pub(crate) fn jst_text(micros: i64) -> String {
    let local = micros + JST;
    let minute = local.rem_euclid(DAY) / (60 * SECOND);
    format!(
        "{}T{:02}:{:02}+09:00",
        Date(local.div_euclid(DAY) as i32),
        minute / 60,
        minute % 60
    )
}

impl Filter {
    fn passes(&self, facts: FxClock) -> bool {
        self.weekdays
            .as_ref()
            .is_none_or(|days| days.contains(&facts.weekday))
            && self.time.is_none_or(|(from, to)| {
                let m = facts.minute_of_day;
                if from <= to {
                    from <= m && m < to
                } else {
                    m >= from || m < to
                }
            })
            && self.gotobi.is_none_or(|want| want == facts.gotobi)
            && self.month_end.is_none_or(|want| want == facts.month_end)
    }

    fn canonical(&self) -> Value {
        let mut out = Map::new();
        if let Some(days) = &self.weekdays {
            out.insert("weekday".into(), json!(days));
        }
        if let Some((from, to)) = self.time {
            let text = |m: u32| format!("{:02}:{:02}", m / 60, m % 60);
            out.insert("time_jst".into(), json!([text(from), text(to)]));
        }
        if let Some(gotobi) = self.gotobi {
            out.insert("gotobi".into(), json!(gotobi));
        }
        if let Some(month_end) = self.month_end {
            out.insert("month_end".into(), json!(month_end));
        }
        Value::Object(out)
    }
}

pub(crate) fn only_keys(
    object: &Map<String, Value>,
    known: &[&str],
    what: &str,
) -> Result<(), QqlError> {
    match object.keys().find(|key| !known.contains(&key.as_str())) {
        Some(key) => Err(invalid(format!(
            "{what} に知らないキー `{key}` があります（使えるのは {}）",
            known.join("、")
        ))),
        None => Ok(()),
    }
}

fn filter(value: &Value) -> Result<Filter, QqlError> {
    let Value::Object(object) = value else {
        return if value.is_null() {
            Ok(Filter::default())
        } else {
            Err(invalid("where はオブジェクトです"))
        };
    };
    only_keys(
        object,
        &["weekday", "time_jst", "gotobi", "month_end"],
        "where",
    )?;
    let flag = |key: &str| match &object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => Err(invalid(format!("where.{key} は真偽値です"))),
    };
    let weekdays = match object.get("weekday") {
        None | Some(Value::Null) => None,
        Some(Value::Array(days)) if !days.is_empty() => {
            let mut out: Vec<u8> = days
                .iter()
                .map(|d| match d.as_u64() {
                    Some(d @ 1..=7) => Ok(d as u8),
                    _ => Err(invalid("where.weekday は 1（月）〜7（日）の配列です")),
                })
                .collect::<Result<_, _>>()?;
            out.sort_unstable();
            out.dedup();
            Some(out)
        }
        _ => return Err(invalid("where.weekday は 1（月）〜7（日）の配列です")),
    };
    let time = match object.get("time_jst") {
        None | Some(Value::Null) => None,
        Some(Value::Array(pair)) if pair.len() == 2 => {
            let at = |v: &Value| {
                v.as_str().and_then(minute_of_day).ok_or_else(|| {
                    invalid("where.time_jst は [\"HH:MM\", \"HH:MM\"]（始まりを含み、終わりを含まない）です")
                })
            };
            let (from, to) = (at(&pair[0])?, at(&pair[1])?);
            if from == to {
                return Err(invalid("where.time_jst の始まりと終わりが同じです"));
            }
            Some((from, to))
        }
        _ => {
            return Err(invalid(
                "where.time_jst は [\"HH:MM\", \"HH:MM\"]（始まりを含み、終わりを含まない）です",
            ));
        }
    };
    Ok(Filter {
        weekdays,
        time,
        gotobi: flag("gotobi")?,
        month_end: flag("month_end")?,
    })
}

/// What the kinds that read a pair's bars share: the pair, the frame, the period and where a
/// day begins.
#[derive(Clone, Copy)]
pub(crate) struct Span {
    pub source: Source,
    pub pair: &'static str,
    pub frame: FxFrame,
    pub from: i64,
    pub to: i64,
    /// Microseconds after 00:00 UTC.
    pub day_start: i64,
    /// Minutes after 00:00 in Japan.
    pub day_start_jst: u32,
}

impl Span {
    /// The same period and day of the pair, in another frame.
    pub fn in_frame(&self, frame: FxFrame) -> Span {
        Span {
            source: self.source,
            frame,
            ..*self
        }
    }

    /// The asset's name.
    pub fn asset(&self) -> String {
        asset_from(self.source, self.pair)
    }

    /// Writes what a canonical query says of the source beside its `asset` (`spread_pips`).
    pub fn canonical_into(&self, canonical: &mut Value) {
        match self.source {
            Source::Gmo => {}
            Source::Ecb { spread_pips } => canonical["spread_pips"] = json!(spread_pips),
            Source::Crypto { spread_bps } => canonical["spread_bps"] = json!(spread_bps),
        }
    }

    /// Whether the source can be read at all (the file of the reference rates).
    pub fn check(&self, view: &View) -> Result<(), QqlError> {
        if let Source::Ecb { .. } = self.source {
            view.fx_reference()
                .map_err(|error| QqlError::new("QQL_INTERNAL", error.to_string()))?;
        }
        Ok(())
    }

    /// The bars of `frame` of `pair` that begin in `from..to` ([`source_bars`]).
    pub fn bars(
        &self,
        view: &View,
        of: (&str, FxFrame),
        period: (i64, i64),
        live: qrp_data::FxTail<'_>,
    ) -> FxBars {
        source_bars(view, self.source, of, period, self.day_start, live)
    }

    pub fn day_start_text(&self) -> String {
        format!(
            "{:02}:{:02}",
            self.day_start_jst / 60,
            self.day_start_jst % 60
        )
    }
}

/// `asset`, `frame`, `from`, `to` and `day_start` of a query.
pub(crate) fn span(object: &Map<String, Value>) -> Result<Span, QqlError> {
    let text = |key: &str| object.get(key).and_then(Value::as_str);
    let assets = || {
        format!(
            "{}。ECB の参照レートの日足は ecb.fx.<ペア>.d1（例 ecb.fx.usdjpy.d1。frame は d1、spread_pips が要ります）。暗号資産は {}（spread_bps が要ります）",
            FX_REAL_PAIRS
                .iter()
                .map(|pair| asset_of(pair))
                .collect::<Vec<_>>()
                .join("、"),
            CRYPTO_SYMBOLS
                .iter()
                .map(|symbol| crypto_asset_of(symbol))
                .collect::<Vec<_>>()
                .join("、")
        )
    };
    let asset =
        text("asset").ok_or_else(|| invalid(format!("asset が要ります（{}）", assets())))?;
    let reference = reference_pair_of(asset);
    let crypto = crypto_symbol_of(asset);
    let pair = pair_of(asset)
        .or_else(|| made_up_pair_of(asset))
        .or(reference)
        .or(crypto)
        .ok_or_else(|| invalid(format!("asset `{asset}` はありません（{}）", assets())))?;
    let frames = FxFrame::ALL.map(FxFrame::name).join("、");
    let frame = text("frame")
        .and_then(FxFrame::from_name)
        .ok_or_else(|| invalid(format!("frame は {frames} のどれかです")))?;
    let spread_bps = object.get("spread_bps").filter(|v| !v.is_null());
    if crypto.is_none() && spread_bps.is_some() {
        return Err(invalid(
            "spread_bps は暗号資産の asset（gmo.crypto.<銘柄>.m1）のときだけ書けます",
        ));
    }
    let source = match (reference, object.get("spread_pips")) {
        (None, None | Some(Value::Null)) if crypto.is_some() => {
            let spread_bps = spread_bps
                .and_then(Value::as_f64)
                .filter(|bps| bps.is_finite() && (0.0..10_000.0).contains(bps))
                .ok_or_else(|| {
                    invalid(format!(
                        "asset `{asset}` には spread_bps（0以上 10000 未満の数。BID と ASK の差の仮定を、値に対する割合で。1 bps = 0.01%）が要ります（暗号資産の1分足は約定の値で、BID・ASK がありません）"
                    ))
                })?;
            Source::Crypto { spread_bps }
        }
        (None, None | Some(Value::Null)) => Source::Gmo,
        (None, Some(_)) => {
            return Err(invalid(
                "spread_pips は ECB の参照レートの asset（ecb.fx.<ペア>.d1）のときだけ書けます（gmo.fx の足は BID と ASK を持っています）",
            ));
        }
        (Some(_), spread) => {
            if frame != FxFrame::D1 {
                return Err(invalid(format!(
                    "asset `{asset}` の frame は d1 だけです（ECB の参照レートは1日に1つの値です）"
                )));
            }
            let spread_pips = spread
                .and_then(Value::as_f64)
                .filter(|pips| pips.is_finite() && *pips >= 0.0)
                .ok_or_else(|| {
                    invalid(format!(
                        "asset `{asset}` には spread_pips（0以上の数。BID と ASK の差の仮定、pips）が要ります（ECB の参照レートは1つの値で、BID・ASK がありません）"
                    ))
                })?;
            Source::Ecb { spread_pips }
        }
    };
    let when = |key: &str| {
        text(key).and_then(instant).ok_or_else(|| {
            invalid(format!(
                "{key} は `YYYY-MM-DD`（日本時間の 0:00）か `YYYY-MM-DDTHH:MM`（日本時間。`Z` や `+09:00` を付けてもよい。秒は `:00` だけ）です / `{key}` is `YYYY-MM-DD` (00:00 Japan time) or `YYYY-MM-DDTHH:MM` (Japan time; `Z` or `+09:00` may follow; seconds only `:00`), and it is required"
            ))
        })
    };
    let (from, to) = (when("from")?, when("to")?);
    if from >= to {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "from は to より前にします（to の時刻は含みません） / `from` must be before `to` (the instant `to` is not included)",
        ));
    }
    let day_start_text = match object.get("day_start") {
        None | Some(Value::Null) => DEFAULT_DAY_START,
        Some(Value::String(s)) => s.as_str(),
        _ => return Err(invalid("day_start は \"HH:MM\"（日本時間）です")),
    };
    let day_start_jst = minute_of_day(day_start_text)
        .ok_or_else(|| invalid("day_start は \"HH:MM\"（日本時間）です"))?;
    let day_start = (i64::from(day_start_jst) * FX_MINUTE_MICROS - JST).rem_euclid(DAY);
    Ok(Span {
        source,
        pair,
        frame,
        from,
        to,
        day_start,
        day_start_jst,
    })
}

/// `limit` and whether `order` is `desc`.
pub(crate) fn limit_order(object: &Map<String, Value>) -> Result<(usize, bool), QqlError> {
    let limit = match object.get("limit") {
        None | Some(Value::Null) => DEFAULT_LIMIT,
        Some(value) => match value.as_u64() {
            Some(n) if (1..=MAX_LIMIT as u64).contains(&n) => n as usize,
            _ => return Err(invalid(format!("limit は 1〜{MAX_LIMIT} の整数です"))),
        },
    };
    let newest_first = match object.get("order") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) if s == "asc" => false,
        Some(Value::String(s)) if s == "desc" => true,
        _ => return Err(invalid("order は asc（古い順）か desc（新しい順）です")),
    };
    Ok((limit, newest_first))
}

/// What the view holds of the pair at all, so that an empty answer can be told from a period
/// outside the data.
pub(crate) fn held(view: &View, source: Source, pair: &str, day_start: i64) -> Value {
    let all = source_bars(
        view,
        source,
        (pair, FxFrame::D1),
        (i64::MIN, i64::MAX),
        day_start,
        qrp_data::FxTail {
            minutes: &[],
            until: i64::MAX,
        },
    );
    match (all.open_times.first(), all.open_times.last()) {
        (Some(first), Some(last)) => json!({
            "first_day": jst_text(*first),
            "last_day": jst_text(*last),
            "minutes": all.minutes.iter().map(|n| u64::from(*n)).sum::<u64>(),
        }),
        _ => Value::Null,
    }
}

/// Checks an `fx_bars` query and gives its canonical form (every default written out) and id.
pub fn compile(query: &Value) -> Result<FxBarsQuery, QqlError> {
    let Value::Object(object) = query else {
        return Err(invalid("query はオブジェクトです"));
    };
    only_keys(
        object,
        &[
            "kind",
            "asset",
            "frame",
            "from",
            "to",
            "day_start",
            "spread_pips",
            "spread_bps",
            "where",
            "limit",
            "order",
        ],
        "fx_bars",
    )?;
    let span = span(object)?;
    let filter = filter(object.get("where").unwrap_or(&Value::Null))?;
    let (limit, newest_first) = limit_order(object)?;
    let Span {
        source,
        pair,
        frame,
        from,
        to,
        day_start,
        day_start_jst,
    } = span;
    let mut canonical = json!({
        "kind": "fx_bars",
        "asset": asset_from(source, pair),
        "frame": frame.name(),
        "from": jst_text(from),
        "to": jst_text(to),
        "day_start": format!("{:02}:{:02}", day_start_jst / 60, day_start_jst % 60),
        "where": filter.canonical(),
        "limit": limit,
        "order": if newest_first { "desc" } else { "asc" },
    });
    match source {
        Source::Gmo => {}
        Source::Ecb { spread_pips } => canonical["spread_pips"] = json!(spread_pips),
        Source::Crypto { spread_bps } => canonical["spread_bps"] = json!(spread_bps),
    }
    Ok(FxBarsQuery {
        id: crate::query::hex(&Sha256::digest(canonical.to_string().as_bytes())),
        canonical,
        source,
        pair,
        frame,
        from,
        to,
        day_start,
        filter,
        limit,
        newest_first,
    })
}

pub const COLUMNS: [&str; 15] = [
    "t",
    "bid_open",
    "bid_high",
    "bid_low",
    "bid_close",
    "ask_open",
    "ask_high",
    "ask_low",
    "ask_close",
    "mid_close",
    "spread_close",
    "minutes",
    "weekday",
    "gotobi",
    "month_end",
];

fn mean_std(values: &[f64]) -> (Option<f64>, Option<f64>) {
    if values.is_empty() {
        return (None, None);
    }
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let std = (values.len() > 1)
        .then(|| (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt());
    (Some(mean), std)
}

/// What the bars that passed say together: counts and plain statistics, no judgement.
fn summary(bars: &FxBars, passed: &[usize], pip: f64) -> Value {
    let mid = |value: usize, i: usize| bars.middle(value, i);
    let spreads: Vec<f64> = passed
        .iter()
        .map(|&i| bars.ask[3][i] - bars.bid[3][i])
        .collect();
    let ranges: Vec<f64> = passed.iter().map(|&i| mid(1, i) - mid(2, i)).collect();
    // Each bar's own move, from its open to its close (not from the bar before it: the bars
    // that passed need not follow one another).
    let moves: Vec<f64> = passed
        .iter()
        .map(|&i| mid(3, i) / mid(0, i) - 1.0)
        .collect();
    let (spread_mean, _) = mean_std(&spreads);
    let (range_mean, _) = mean_std(&ranges);
    let (move_mean, move_std) = mean_std(&moves);
    // The same move as a difference of the price, in pips.
    let pips: Vec<f64> = passed
        .iter()
        .map(|&i| (mid(3, i) - mid(0, i)) / pip)
        .collect();
    let (pips_mean, pips_std) = mean_std(&pips);
    json!({
        "bars": passed.len(),
        "minutes": passed.iter().map(|&i| u64::from(bars.minutes[i])).sum::<u64>(),
        "crossed": spreads.iter().filter(|s| **s < 0.0).count(),
        "spread_close": {
            "mean": spread_mean,
            "max": spreads.iter().copied().reduce(f64::max),
        },
        "range_mid_mean": range_mean,
        "open_to_close_mid": {
            "mean": move_mean,
            "std": move_std,
            "mean_pips": pips_mean,
            "std_pips": pips_std,
            "up": moves.iter().filter(|m| **m > 0.0).count(),
            "down": moves.iter().filter(|m| **m < 0.0).count(),
            "flat": moves.iter().filter(|m| **m == 0.0).count(),
        },
    })
}

/// Runs an `fx_bars` query over `view`.
pub fn run(view: &View, query: &FxBarsQuery) -> Result<Value, QqlError> {
    if let Source::Ecb { .. } = query.source {
        view.fx_reference()
            .map_err(|error| QqlError::new("QQL_INTERNAL", error.to_string()))?;
    }
    let bars = source_bars(
        view,
        query.source,
        (query.pair, query.frame),
        (query.from, query.to),
        query.day_start,
        qrp_data::FxTail {
            minutes: &[],
            until: i64::MAX,
        },
    );
    let facts: Vec<FxClock> = bars.open_times.iter().map(|t| fx_clock(*t)).collect();
    let passed: Vec<usize> = (0..bars.len())
        .filter(|&i| query.filter.passes(facts[i]))
        .collect();
    let shown: Vec<usize> = if query.newest_first {
        passed.iter().rev().take(query.limit).copied().collect()
    } else {
        passed.iter().take(query.limit).copied().collect()
    };
    let rows: Vec<Value> = shown
        .iter()
        .map(|&i| {
            let (bid, ask) = (bars.bid[3][i], bars.ask[3][i]);
            let mut row = vec![json!(jst_text(bars.open_times[i]))];
            row.extend((0..4).map(|value| json!(bars.bid[value][i])));
            row.extend((0..4).map(|value| json!(bars.ask[value][i])));
            row.extend([
                json!(qrp_data::decimal::middle(bid, ask)),
                json!(ask - bid),
                json!(bars.minutes[i]),
                json!(facts[i].weekday),
                json!(facts[i].gotobi),
                json!(facts[i].month_end),
            ]);
            Value::Array(row)
        })
        .collect();
    let held = held(view, query.source, query.pair, query.day_start);
    let mut result = json!({
        "kind": "fx_bars",
        "asset": asset_from(query.source, query.pair),
        "pair": query.pair,
        "frame": query.frame.name(),
        "columns": COLUMNS,
        "rows": rows,
        "total_rows": passed.len(),
        "bars_in_period": bars.len(),
        "truncated": passed.len() > shown.len(),
        "pip_size": pip_of(query.source, query.pair),
        "summary": summary(&bars, &passed, pip_of(query.source, query.pair)),
        "held": held,
        "notes": [
            "時刻は足の始まり（日本時間）。足は1分足から読むときに作り、1分足が1本もない足は出ません（minutes は足を作った1分足の本数）",
            "weekday は 1（月）〜7（日）。gotobi は日付が5の倍数の平日、または土日が5の倍数の日のときの直前の金曜。month_end は月の最後の平日。どちらも祝日は見ていません",
            "mid は BID と ASK の平均、spread は ASK − BID。summary.crossed は ASK < BID の足の数",
        ],
    });
    if let Some(note) = source_note(query.source) {
        result["notes"]
            .as_array_mut()
            .expect("the notes")
            .push(json!(note));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The made-up pair is in the table of the codes and at no door of a real market: no
    /// asset names it, and the real pairs keep their codes (the position in the table).
    #[test]
    fn the_made_up_pair_has_a_code_of_its_own_and_no_asset_of_a_real_market() {
        let all = qrp_data::FX_PAIRS;
        assert_eq!(all[..14], FX_REAL_PAIRS);
        assert_eq!(all[14], qrp_data::FX_SYNTHETIC_PAIR);
        assert_eq!((all[0], all[13]), ("USD_JPY", "EUR_GBP"));
        assert_eq!(pair_of("gmo.fx.usdjpy.m1"), Some("USD_JPY"));
        assert_eq!(pair_of("gmo.fx.xtsjpy.m1"), None);
        assert_eq!(pair_of(MADE_UP_ASSET), None);
        assert_eq!(
            made_up_pair_of(MADE_UP_ASSET),
            Some(qrp_data::FX_SYNTHETIC_PAIR)
        );
        assert_eq!(made_up_pair_of("gmo.fx.usdjpy.m1"), None);
        assert_eq!(asset_of(qrp_data::FX_SYNTHETIC_PAIR), MADE_UP_ASSET);
        assert_eq!(reference_pair_of("ecb.fx.xtsjpy.d1"), None);
        assert_eq!(qrp_data::fx_pair_of_input("xtsjpy"), None);
    }

    #[test]
    fn a_pip_is_a_hundredth_against_the_yen_and_a_ten_thousandth_otherwise() {
        for pair in FX_REAL_PAIRS {
            let expected = if pair.ends_with("JPY") { 0.01 } else { 0.0001 };
            assert_eq!(fx_pip_size(pair), expected, "{pair}");
        }
        assert_eq!(fx_pip_size("USD_JPY"), 0.01);
        assert_eq!(fx_pip_size("EUR_GBP"), 0.0001);
    }

    #[test]
    fn a_query_of_the_bars_or_of_a_value_made_of_them_is_an_fx_query() {
        assert!(is_fx(&json!({"kind": "fx_bars"})));
        assert!(is_fx(&json!({"kind": "fx_trial"})));
        assert!(is_fx(&json!({
            "kind": "search",
            "inputs": "input primary s: equity_bar\ninput fx: fx_session",
        })));
        assert!(!is_fx(&json!({
            "kind": "search",
            "inputs": "input primary s: equity_bar\ninput fx: usdjpy",
        })));
        assert!(!is_fx(&json!({"kind": "search"})));
    }

    #[test]
    fn an_asset_names_its_pair_and_an_instant_is_read_in_japans_time() {
        assert_eq!(pair_of("gmo.fx.usdjpy.m1"), Some("USD_JPY"));
        assert_eq!(pair_of("gmo.fx.eurusd.m1"), Some("EUR_USD"));
        assert_eq!(asset_of("USD_JPY"), "gmo.fx.usdjpy.m1");
        for wrong in ["gmo.fx.usdjpy", "boj.fx.usdjpy", "gmo.fx.xxxyyy.m1", ""] {
            assert_eq!(pair_of(wrong), None, "{wrong}");
        }
        let utc = |text: &str| instant(text).unwrap();
        // 2026-11-24 00:00 in Japan is 2026-11-23 15:00 UTC.
        assert_eq!(utc("2026-11-24"), utc("2026-11-23T15:00Z"));
        assert_eq!(utc("2026-11-24T05:05"), utc("2026-11-23T20:05:00+00:00"));
        assert_eq!(utc("2026-11-24T05:05:00+09:00"), utc("2026-11-24T05:05"));
        assert_eq!(utc("2026-11-23T15:05-05:00"), utc("2026-11-24T05:05"));
        assert_eq!(jst_text(utc("2026-11-24T05:05")), "2026-11-24T05:05+09:00");
        for wrong in [
            "2026-11-24T5:05",
            "2026-11-24 05:05",
            "2026-13-01",
            "2026-11-24T25:00",
            // To the minute: seconds would be dropped by the canonical form.
            "2026-11-24T05:05:30",
            "2026-11-24T05:05:30+09:00",
            "x",
        ] {
            assert_eq!(instant(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_facts_of_a_day_are_its_weekday_its_five_ten_day_and_the_months_last_weekday() {
        let at = |text: &str| fx_clock(instant(text).unwrap());
        // 2026-11-24 is a Tuesday.
        let f = at("2026-11-24T09:55");
        assert_eq!(
            (f.weekday, f.minute_of_day, f.gotobi, f.month_end),
            (2, 595, false, false)
        );
        // The 25th, a Wednesday.
        assert!(at("2026-11-25T00:00").gotobi);
        // 2026-11-13 is a Friday and the 15th the Sunday after it: the Friday stands for it.
        assert!(at("2026-11-13T12:00").gotobi);
        assert!(!at("2026-11-12T12:00").gotobi);
        // The 15th itself (a Sunday) is not: the Friday took its place.
        assert!(!at("2026-11-15T12:00").gotobi);
        // November 2026 ends on Monday the 30th; October 2026 on Saturday the 31st, so its
        // last weekday is Friday the 30th.
        assert!(at("2026-11-30T23:59").month_end);
        assert!(!at("2026-11-27T12:00").month_end);
        assert!(at("2026-10-30T12:00").month_end);
        assert!(!at("2026-10-31T12:00").month_end);
        // The facts are of Japan's day: 2026-11-24 20:00 UTC is already the 25th there.
        assert!(fx_clock(instant("2026-11-24T20:00Z").unwrap()).gotobi);
        assert_eq!(fx_clock(0).weekday, 4);
    }

    #[test]
    fn a_query_is_checked_and_written_out_with_its_defaults() {
        let query = compile(&json!({
            "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "m5",
            "from": "2026-11-02", "to": "2026-11-03T06:00",
            "where": {"weekday": [5, 1, 1], "time_jst": ["22:00", "02:00"], "gotobi": true},
        }))
        .unwrap();
        assert_eq!(
            query.canonical,
            json!({
                "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "m5",
                "from": "2026-11-02T00:00+09:00", "to": "2026-11-03T06:00+09:00",
                "day_start": "06:00",
                "where": {"weekday": [1, 5], "time_jst": ["22:00", "02:00"], "gotobi": true},
                "limit": 100, "order": "asc",
            })
        );
        // 06:00 in Japan is 21:00 UTC.
        assert_eq!(query.day_start, 21 * 3600 * SECOND);
        // The canonical form compiles to itself, with the same id.
        let again = compile(&query.canonical).unwrap();
        assert_eq!(
            (again.id.clone(), again.canonical.clone()),
            (query.id.clone(), query.canonical.clone())
        );
        assert!(crate::is_query_id(&query.id));
        // Over midnight: 22:00..02:00.
        let passes = |text: &str| {
            query.filter.time.is_some_and(|_| {
                Filter {
                    time: query.filter.time,
                    ..Filter::default()
                }
                .passes(fx_clock(instant(text).unwrap()))
            })
        };
        assert!(passes("2026-11-02T23:30") && passes("2026-11-03T01:59"));
        assert!(!passes("2026-11-03T02:00") && !passes("2026-11-02T21:59"));

        let refused = |query: Value| compile(&query).unwrap_err().code;
        let base = |change: &dyn Fn(&mut Value)| {
            let mut q = json!({"kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "h1", "from": "2026-11-02", "to": "2026-11-03"});
            change(&mut q);
            q
        };
        assert!(compile(&base(&|_| {})).is_ok());
        assert_eq!(
            refused(base(&|q| q["asset"] = json!("boj.fx.usdjpy"))),
            "QQL_INVALID_QUERY"
        );
        assert_eq!(
            refused(base(&|q| q["frame"] = json!("m2"))),
            "QQL_INVALID_QUERY"
        );
        assert_eq!(
            refused(base(&|q| q["to"] = json!("2026-11-02"))),
            "INVALID_RANGE"
        );
        assert_eq!(
            refused(base(&|q| q["limit"] = json!(0))),
            "QQL_INVALID_QUERY"
        );
        assert_eq!(
            refused(base(&|q| q["limit"] = json!(MAX_LIMIT + 1))),
            "QQL_INVALID_QUERY"
        );
        assert_eq!(
            refused(base(&|q| q["where"] = json!({"hour": 9}))),
            "QQL_INVALID_QUERY"
        );
        assert_eq!(
            refused(base(&|q| q["where"] = json!({"weekday": [0]}))),
            "QQL_INVALID_QUERY"
        );
        assert_eq!(
            refused(base(
                &|q| q["where"] = json!({"time_jst": ["09:00", "09:00"]})
            )),
            "QQL_INVALID_QUERY"
        );
        assert_eq!(
            refused(base(&|q| q["let"] = json!({}))),
            "QQL_INVALID_QUERY"
        );
        assert_eq!(
            refused(base(&|q| q["day_start"] = json!("6"))),
            "QQL_INVALID_QUERY"
        );
        assert!(
            is_fx(&json!({"kind": "fx_bars"}))
                && !is_fx(&json!({"kind": "search"}))
                && !is_fx(&json!({}))
        );
    }
}
