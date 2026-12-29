//! 撮影・動作確認のための、合成の為替レートを流すプロバイダ(Provider Spec 0.2)。
//!
//! - 外へ通信しない。口座・API キー・注文は持たない(`--perf`・`--venue` のにせの取引先を除く。venue.rs)。
//! - 値は時刻の関数([`mid`])。同じ設定なら、いつ・何度頼んでも同じ時刻に同じ値が出る。
//!   `market.history` の1分足と、`subscribe` の `market.quote` は同じ関数から作るので、
//!   流れたレートから QRP が作る足と、あとで取る履歴の足はつながる。
//! - 合成の相場は休まない(週末も値が出る)。
//! - 速さ(`--speed`)と揺れの大きさ(`--swing`)、流す間隔(`--tick-ms`)、種(`--seed`)は
//!   設定で替える。設定を替えると値の列が替わる(前に取った履歴とはつながらない)。
//! - 値は整数だけで計算する(2026-12-16、機械によらず同じ値にするため)。それまでの浮動小数の
//!   関数とは値が違うので、前の版で取った履歴の足とはつながらない。水準からの離れは揺れの
//!   大きさに比例する(前は指数)。

#[cfg(test)]
mod tests;
mod universe;
mod venue;

use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const NAME: &str = "synth-fx";
/// `--perf` のときの名前(性能測定用。にせの約定の口を持つ)。
const PERF_NAME: &str = "synth-perf";
/// `--perf` のときの `--tick-ms` の下限。
const PERF_TICK_MIN_MS: i64 = 10;
/// ふつうの時の `--tick-ms` の下限(50の倍数)。
const TICK_MIN_MS: i64 = 50;
const DATASET: &str = "fx.m1";
const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;
/// 値を決める時刻の刻み。履歴の足はこの刻みの値の4本値で、流すレートもこの刻みの上の値。
const GRID_MS: i64 = 250;
/// 履歴を取れる最初の時刻(2026-01-01T00:00:00Z)。
const FIRST_MS: i64 = 1_767_225_600_000;
/// `--history-from` で選べる、履歴の始まりの下限(2000-01-01T00:00:00Z)。
const EARLIEST_MS: i64 = 946_684_800_000;
/// 通貨ペア(QRP の表 `qrp_data::FX_PAIRS` と同じ並び)、作りものの水準と BID と ASK の差。
/// 水準と差は値の刻み(1 pip の10分の1。円の通貨ペアは 0.001、ほかは 0.00001)の数。
/// 終わりの `XTS_JPY` は架空のペア(画面の表示 DIG/JPY。XTS は ISO 4217 の試験用のコード)で、
/// `--pairs` で名指した時だけ流す。足しても、ほかのペアの値は変わらない(値はペアの位置で決まる)。
const BASE_PAIRS: [(&str, i64, i64); 15] = [
    ("USD_JPY", 148_200, 2),
    ("EUR_JPY", 160_400, 5),
    ("GBP_JPY", 187_900, 9),
    ("AUD_JPY", 96_700, 6),
    ("NZD_JPY", 88_300, 8),
    ("CAD_JPY", 107_600, 12),
    ("CHF_JPY", 168_100, 14),
    ("EUR_USD", 108_200, 3),
    ("GBP_USD", 126_800, 8),
    ("AUD_USD", 65_200, 7),
    ("NZD_USD", 59_600, 12),
    ("USD_CAD", 137_700, 14),
    ("USD_CHF", 88_100, 15),
    ("EUR_GBP", 85_300, 9),
    ("XTS_JPY", 100_000, 3),
];
/// 全部の通貨ペア: 初めの15は上の表。そのあとは架空の通貨どうしのペア(universe.rs。
/// `--pairs` で名指した時だけ流す。足しても、前の15の値は変わらない)。
const PAIRS: [(&str, i64, i64); universe::FIRST + universe::MEMBERS.len()] = {
    let mut all = [("", 0, 0); universe::FIRST + universe::MEMBERS.len()];
    let mut i = 0;
    while i < BASE_PAIRS.len() {
        all[i] = BASE_PAIRS[i];
        i += 1;
    }
    let mut m = 0;
    while m < universe::MEMBERS.len() {
        all[universe::FIRST + m] = universe::pair_row(m);
        m += 1;
    }
    all
};
/// 引数 `--pairs` が無い時に流すペア(`PAIRS` の初めの14。実在の名前の通貨ペア)。
const DEFAULT_PAIRS: usize = 14;
/// 揺れを重ねる周期(ミリ秒)と、その波の大きさ。短い波から長い波まで。大きさは
/// 周期の平方根に比べる(酔歩に近い見え方): `round(sqrt(周期 / 1分) * 2^16)`。
/// 値は重ねた波の和なので、水準から離れ続けない。
const WAVES: [(i64, i64); 12] = [
    (500, 5_983),
    (2_000, 11_965),
    (8_000, 23_930),
    (30_000, 46_341),
    (120_000, 92_682),
    (480_000, 185_364),
    (1_800_000, 358_955),
    (7_200_000, 717_911),
    (28_800_000, 1_435_822),
    (86_400_000, 2_486_916),
    (345_600_000, 4_973_833),
    (1_382_400_000, 9_947_665),
];
/// 1分の波の大きさ(水準に対する割合)は `SIGMA_PER / SIGMA_OF` = 0.00011。`--swing` はこれに掛ける。
const SIGMA_PER: i128 = 11;
const SIGMA_OF: i128 = 100_000;
/// [`mid`] の単位: 値の刻みの `1 / MID_UNIT`。
pub const MID_UNIT: i64 = 1 << 10;
/// `--speed`・`--swing` を持つ単位(千分の1)。
const MILLI: i64 = 1_000;

/// 外に出す通貨ペアの名前。
fn label(pair: usize) -> &'static str {
    PAIRS[pair].0
}

/// 本体の隠しコマンドの最初の引数: `quantsdig __provider synth-fx [synth-fx の引数]`。
pub const PROVIDER_ARG: &str = "__provider";
/// 隠しコマンドの2つ目の引数(このプロバイダの名前)。
pub const COMMAND_NAME: &str = NAME;

/// 配る版に同梱する synth-fx の宣言(provider.json の中身)。ファイルには置かず、QRP が
/// インストール時の合成データ(`demo/ACTIVE`)の間だけ登録する。起動は本体の隠しコマンドで、
/// 本体の横の実行ファイルとして解く(同梱のプロバイダの扱い、provider.md §10.1)。
pub const DECLARATION: &str = r#"{
  "name": "synth-fx",
  "version": "0.2.0",
  "protocol": {"min": "0.2", "max": "0.2"},
  "command": {"windows": ["quantsdig.exe", "__provider", "synth-fx"], "unix": ["quantsdig", "__provider", "synth-fx"]},
  "hosts": [],
  "synthetic": true,
  "needs": ["インストール時の合成データの間だけ動く。合成データを外すと止まり、貯まった足も消える", "流れる値はすべて作りもので、実在の相場ではない"]
}"#;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub seed: u64,
    /// 速さの千分の1(1000 で等速)。
    pub speed: i64,
    /// 揺れの大きさの千分の1(1000 で既定)。
    pub swing: i64,
    /// 細かい揺れ(universe.rs の `micro`)を重ねる。複数ペアの構成の時だけ(`--pairs` に架空のペアがある時)。
    /// 単独の DIG/JPY の値は変えないため、既定は偽。
    pub fine: bool,
}

struct Config {
    shape: Shape,
    tick_ms: i64,
    /// 性能測定(`--perf`): 名前 synth-perf、にせの約定の口、刻みごとに全ペアを知らせる、10 ms から。
    perf: bool,
    /// にせの取引先だけを付ける(`--venue`): 名前は synth-fx のまま、流し方もふつうのまま、
    /// 宣言に注文の口(`--perf` と同じ形)を足す。`--perf` はこれを含む。
    venue: bool,
    /// `--perf`・`--venue` の成行が約定するまでの時間(ms)。
    fill_ms: i64,
    /// 流す・履歴を出す・宣言するペア(`PAIRS` の位置、`PAIRS` の順)。`--pairs` で絞る。
    pairs: Vec<usize>,
    /// 履歴を取れる最初の時刻(`--history-from`。既定は `FIRST_MS`)。
    first_ms: i64,
}

fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut cfg = Config {
        shape: Shape {
            seed: 1,
            speed: MILLI,
            swing: MILLI,
            fine: false,
        },
        tick_ms: 500,
        perf: args.iter().any(|a| a == "--perf"),
        venue: args.iter().any(|a| a == "--perf" || a == "--venue"),
        fill_ms: 0,
        pairs: (0..DEFAULT_PAIRS).collect(),
        first_ms: FIRST_MS,
    };
    let tick_min = if cfg.perf {
        PERF_TICK_MIN_MS
    } else {
        TICK_MIN_MS
    };
    let mut tick_given = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} に値がありません"))
        };
        // 10進の文字列から千分の1の整数に(小数4桁目以下は丸める)。
        let ranged = |text: String, name: &str| -> Result<i64, String> {
            match text.parse::<f64>() {
                Ok(x) if (0.1..=20.0).contains(&x) => Ok((x * MILLI as f64).round() as i64),
                _ => Err(format!("{name} は 0.1〜20 の数")),
            }
        };
        match a.as_str() {
            "--seed" => {
                cfg.shape.seed = value()?
                    .parse()
                    .map_err(|_| "--seed は0以上の整数".to_string())?;
            }
            "--speed" => cfg.shape.speed = ranged(value()?, "--speed")?,
            "--swing" => cfg.shape.swing = ranged(value()?, "--swing")?,
            "--tick-ms" => {
                let ms: i64 = value()?
                    .parse()
                    .map_err(|_| "--tick-ms は整数".to_string())?;
                if !(tick_min..=5_000).contains(&ms) || ms % tick_min != 0 {
                    return Err(format!("--tick-ms は {tick_min} の倍数で {tick_min}〜5000"));
                }
                // 250 より長い間隔は、これまで通り 250 の倍数(履歴の足の刻みと揃えるため)。
                if !cfg.perf && ms > GRID_MS && ms % GRID_MS != 0 {
                    return Err(
                        "--tick-ms は 250 以下なら 50 の倍数、250 より長いなら 250 の倍数".into(),
                    );
                }
                cfg.tick_ms = ms;
                tick_given = true;
            }
            "--history-from" => {
                let text = value()?;
                let day = format!("{text}T00:00:00Z");
                cfg.first_ms = ms_of(&day)
                    .filter(|&ms| text.len() == 10 && (EARLIEST_MS..=now_ms()).contains(&ms))
                    .ok_or_else(|| {
                        "--history-from は 2000-01-01 から今日までの日付(例: 2022-01-01)"
                            .to_string()
                    })?;
            }
            "--perf" | "--venue" => {}
            "--pairs" => {
                let text = value()?;
                let mut pairs = Vec::new();
                for name in text.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    if let Some(set) = universe::set(name) {
                        pairs.extend(set);
                        continue;
                    }
                    let pair = PAIRS
                        .iter()
                        .position(|p| p.0 == name)
                        .ok_or_else(|| format!("--pairs に知らない通貨ペア: {name}"))?;
                    pairs.push(pair);
                }
                pairs.sort_unstable();
                pairs.dedup();
                if pairs.is_empty() {
                    return Err("--pairs は通貨ペアをカンマで(例: XTS_JPY)".into());
                }
                cfg.pairs = pairs;
            }
            "--fill-ms" if cfg.venue => {
                cfg.fill_ms = value()?
                    .parse()
                    .ok()
                    .filter(|ms| (0..=10_000).contains(ms))
                    .ok_or_else(|| "--fill-ms は 0〜10000 の整数".to_string())?;
            }
            other => return Err(format!("知らない引数: {other}")),
        }
    }
    cfg.shape.fine = cfg.pairs.iter().any(|&p| p >= universe::FIRST);
    // 架空のペアを流すなら、毎秒3回以上変わるよう、間隔の既定を100ミリ秒に(名指しが無ければ今まで通り500)。
    if !tick_given && !cfg.perf && cfg.pairs.iter().any(|&p| p >= universe::FIRST) {
        cfg.tick_ms = 100;
    }
    Ok(cfg)
}

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// 格子の点 `i` の値(`-2^24`〜`2^24`。2つの一様な値の和なので、端より中ほどが出やすい)。
fn lattice(seed: u64, pair: usize, octave: usize, i: i64) -> i64 {
    let h = mix(mix(seed ^ ((pair as u64) << 32) ^ ((octave as u64) << 48)) ^ i as u64);
    (h >> 40) as i64 + ((h >> 8) & 0xFF_FFFF) as i64 - (1 << 24)
}

/// 通貨ペア `pair`(`PAIRS` の位置)の、時刻 `ms`(UTC のミリ秒)の中値。値の刻みの
/// `1 / MID_UNIT` の数。時刻だけの関数で、整数だけで計算する(機械によらず同じ値)。
pub fn mid(shape: &Shape, pair: usize, ms: i64) -> i64 {
    if pair >= universe::FIRST {
        return universe::mid(shape, pair, ms);
    }
    let fine = if shape.fine && pair == universe::DIG {
        universe::micro(shape, pair, ms)
    } else {
        0
    };
    let sum = wave_sum(shape, pair, ms, &WAVES.map(|(_, weight)| weight));
    // 水準 × (1 + 揺れ × SIGMA × 和)。和の 2^-40 のうち 2^10 は MID_UNIT と打ち消す。
    let level = PAIRS[pair].1 as i128;
    let away = (level * shape.swing as i128 * SIGMA_PER * sum)
        .div_euclid(MILLI as i128 * SIGMA_OF * (1i128 << 30));
    (level * MID_UNIT as i128 + away + fine) as i64
}

/// 重ねた波の和(単位 2^-40)。`id` は格子の列を選ぶ番号(通貨ペアは `PAIRS` の位置)、`weights` は
/// `WAVES` の並びの波ごとの大きさ。時刻だけの関数。
pub(crate) fn wave_sum(shape: &Shape, id: usize, ms: i64, weights: &[i64; 12]) -> i128 {
    // 時刻は速さを掛けた千分の1ミリ秒。波 k の格子の間隔は 周期 × 1000。
    let t = ms as i128 * shape.speed as i128;
    // 和の単位は 2^-40(格子の 2^-24 × 大きさの 2^-16)。
    let mut sum: i128 = 0;
    for (octave, &(period, _)) in WAVES.iter().enumerate() {
        let span = period as i128 * MILLI as i128;
        let (i, part) = (t.div_euclid(span), t.rem_euclid(span));
        let a = lattice(shape.seed, id, octave, i as i64) as i128;
        let b = lattice(shape.seed, id, octave, i as i64 + 1) as i128;
        sum += ((a * span + (b - a) * part) * weights[octave] as i128).div_euclid(span);
    }
    sum
}

/// 時刻 `ms` の BID と ASK を、値の刻み(1 pip の10分の1)の数で返す。BID は中値から差の半分を
/// 引いて刻みに丸めた値(ちょうど半分は上へ)。
pub fn rate(shape: &Shape, pair: usize, ms: i64) -> (i64, i64) {
    let spread = PAIRS[pair].2;
    let bid = (2 * mid(shape, pair, ms) - spread * MID_UNIT + MID_UNIT).div_euclid(2 * MID_UNIT);
    (bid, bid + spread)
}

/// 値の刻みの数を10進の文字列にする(円の通貨ペアは小数3桁、ほかは5桁)。
pub fn text(pair: usize, steps: i64) -> String {
    let digits = if PAIRS[pair].0.ends_with("_JPY") {
        3
    } else {
        5
    };
    let scale = 10i64.pow(digits);
    format!(
        "{}.{:0width$}",
        steps / scale,
        steps % scale,
        width = digits as usize
    )
}

/// 履歴の足を作る値の刻み(ミリ秒)。流す間隔が250ミリ秒以下なら、その間隔(流したレートから
/// 作った足と履歴の足が、必ず一致する)。250より長い間隔(と `--perf`)は 250 のまま(既定の
/// 値を変えないため。間隔の途中の値は流れないので、流したレートから作った足の高値・安値・終値は
/// 少し違うことがある)。
pub fn grid_ms(tick_ms: i64, perf: bool) -> i64 {
    if perf { GRID_MS } else { tick_ms.min(GRID_MS) }
}

/// `minute`(分の始まり)の足: BID と ASK の `[始値, 高値, 安値, 終値]`(250ミリ秒の刻みの値から)。
pub fn bar(shape: &Shape, pair: usize, minute: i64) -> ([String; 4], [String; 4]) {
    bar_on(shape, pair, minute, GRID_MS)
}

/// `bar` を、`grid` ミリ秒ごとの値から作る(`grid` は 60000 の約数。[`grid_ms`])。
pub fn bar_on(shape: &Shape, pair: usize, minute: i64, grid: i64) -> ([String; 4], [String; 4]) {
    let (first, _) = rate(shape, pair, minute);
    let (mut high, mut low, mut last) = (first, first, first);
    for k in 1..MINUTE_MS / grid {
        let (bid, _) = rate(shape, pair, minute + k * grid);
        high = high.max(bid);
        low = low.min(bid);
        last = bid;
    }
    let spread = PAIRS[pair].2;
    let side = |add: i64| [first, high, low, last].map(|steps| text(pair, steps + add));
    (side(0), side(spread))
}

#[derive(Debug)]
struct Fail {
    code: &'static str,
    message: String,
    /// `error.detail`(`PROTOCOL_MISMATCH` は話せる範囲を返す。provider.md §2.2)。
    detail: Option<Value>,
}

impl Fail {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Fail {
            code,
            message: message.into(),
            detail: None,
        }
    }

    fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }

    fn to_json(&self) -> Value {
        let mut error = json!({"code": self.code, "message": self.message, "retryable": false, "needs_human": false});
        if let Some(detail) = &self.detail {
            error["detail"] = detail.clone();
        }
        error
    }
}

/// 今の時刻(UTC のミリ秒)。
type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// 標準出力への1行。応答と通知が混ざらないよう1つの鍵で書く。通知の seq もここで数える。
pub struct Emitter {
    out: Mutex<(Box<dyn Write + Send>, u64)>,
    clock: Clock,
}

impl Emitter {
    fn write(&self, v: &Value) {
        let mut out = lock(&self.out);
        let _ = writeln!(out.0, "{v}");
        let _ = out.0.flush();
    }

    fn emit(&self, topic: &str, data: Value) {
        let mut out = lock(&self.out);
        out.1 += 1;
        let message = json!({"event": topic, "epoch": "e1", "seq": out.1,
            "at": rfc3339_millis((self.clock)()), "data": data});
        let _ = writeln!(out.0, "{message}");
        let _ = out.0.flush();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Provider {
    shape: Shape,
    tick_ms: i64,
    /// 性能測定(`--perf`): 名前 synth-perf、刻みごとに全ペアを知らせる。
    perf: bool,
    /// にせの取引先(`--perf`・`--venue` のときだけ)と、成行が約定するまでの時間。
    venue: Option<Arc<venue::Venue>>,
    fill_ms: i64,
    /// 扱うペア(`PAIRS` の位置)。ほかのペアは無い物として断る。
    pairs: Vec<usize>,
    /// 履歴を取れる最初の時刻。
    first_ms: i64,
    stage: AtomicU8,
    emitter: Arc<Emitter>,
    /// 流している通貨ペア(`PAIRS` の位置)と、流す糸が動いているか。
    wanted: Arc<Mutex<Vec<usize>>>,
    running: Arc<AtomicBool>,
}

impl Provider {
    fn now_ms(&self) -> i64 {
        (self.emitter.clock)()
    }

    /// 扱うペアの名前から `PAIRS` の位置。
    fn pair_of(&self, name: &str) -> Option<usize> {
        self.pairs.iter().copied().find(|&p| label(p) == name)
    }

    fn name(&self) -> &'static str {
        if self.perf { PERF_NAME } else { NAME }
    }

    /// にせの取引先への呼び出し(`--perf`・`--venue` のときだけ)。読み取りは stage 1、注文は stage 2 から。
    fn venue_call(&self, method: &str, params: &Value) -> Result<Value, Fail> {
        let Some(venue) = &self.venue else {
            return Err(Fail::new(
                "METHOD_NOT_FOUND",
                format!("知らないメソッド: {method}"),
            ));
        };
        let stage = self.stage.load(Ordering::Relaxed);
        let need = if matches!(method, "orders.place" | "orders.cancel") {
            2
        } else {
            1
        };
        if stage < need {
            return Err(Fail::new(
                "READ_ONLY_STAGE",
                format!("{method} は stage {need} 以上で使えます"),
            ));
        }
        let now = self.now_ms();
        match method {
            "accounts.list" => Ok(venue.accounts(now)),
            "account.balance" => Ok(venue.balance(now)),
            "account.positions" => Ok(venue.positions(now)),
            "orders.list" => Ok(venue.list(params, now)),
            "fills.list" => Ok(venue.fills(params)),
            "orders.cancel" => venue.cancel(params, now),
            "orders.place" => {
                // 扱わないペア(`--pairs` で外したもの)の注文は受けない。
                let symbol = params["instrument"]["symbol"].as_str().unwrap_or("");
                if self.pair_of(symbol).is_none() {
                    return Err(Fail::new(
                        "ORDER_NOT_ALLOWED",
                        format!("扱っていない通貨ペアです: {symbol}"),
                    ));
                }
                if self.fill_ms > 0 {
                    std::thread::sleep(Duration::from_millis(self.fill_ms as u64));
                }
                venue.place(params, now, self.now_ms())
            }
            "market.snapshot" => {
                let at = now - now.rem_euclid(PERF_TICK_MIN_MS);
                let keys: Vec<usize> = match params["keys"].as_array() {
                    Some(keys) => keys
                        .iter()
                        .filter_map(Value::as_str)
                        .filter_map(|k| self.pair_of(k))
                        .collect(),
                    None => self.pairs.clone(),
                };
                let mut none = [None; PAIRS.len()];
                Ok(
                    json!({"quotes": quotes(&self.shape, &keys, at, &mut none), "as_of": rfc3339_millis(now)}),
                )
            }
            _ => Err(Fail::new(
                "METHOD_NOT_FOUND",
                format!("知らないメソッド: {method}"),
            )),
        }
    }

    /// 1行を処理して答えを書く。続けるなら真(shutdown で偽)。
    fn handle(&self, line: &str) -> bool {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            self.emitter.write(&json!({"id": null, "error": Fail::new("INVALID_PARAMS", "JSON ではありません").to_json()}));
            return true;
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = match message["method"].as_str() {
            Some("hello") => self.hello(&params),
            Some("spec") => Ok(match &self.venue {
                None => spec(self.tick_ms, &self.pairs, self.first_ms),
                Some(_) => venue_spec(self.tick_ms, &self.pairs, self.first_ms, self.perf),
            }),
            Some("ping") => Ok(json!({"at": rfc3339_ms((self.emitter.clock)())})),
            Some("shutdown") => {
                self.running.store(false, Ordering::Relaxed);
                self.emitter.write(&json!({"id": id, "result": {}}));
                return false;
            }
            Some("market.history") => self.history(&params),
            Some("subscribe") => self.subscribe(&params),
            Some("unsubscribe") => {
                lock(&self.wanted).clear();
                Ok(json!({}))
            }
            Some(method) if self.venue.is_some() && is_venue_method(method) => {
                self.venue_call(method, &params)
            }
            Some(other) => Err(Fail::new(
                "METHOD_NOT_FOUND",
                format!("知らないメソッド: {other}"),
            )),
            None => Err(Fail::new("INVALID_PARAMS", "method は文字列")),
        };
        match result {
            Ok(v) => self.emitter.write(&json!({"id": id, "result": v})),
            Err(f) => self.emitter.write(&json!({"id": id, "error": f.to_json()})),
        }
        true
    }

    fn hello(&self, params: &Value) -> Result<Value, Fail> {
        let range = &params["protocol"];
        let (Some(low), Some(high)) = (
            range["min"].as_str().and_then(version),
            range["max"].as_str().and_then(version),
        ) else {
            return Err(Fail::new("INVALID_PARAMS", "protocol は {min, max}"));
        };
        if !(low <= (0, 2) && (0, 2) <= high) {
            return Err(Fail::new("PROTOCOL_MISMATCH", "話せる版は 0.2 だけです")
                .with_detail(json!({"provider": {"min": "0.2", "max": "0.2"}})));
        }
        let stage = params["stage"].as_u64().unwrap_or(0).min(4) as u8;
        self.stage.store(stage, Ordering::Relaxed);
        Ok(
            json!({"protocol": "0.2", "provider": {"name": self.name(), "version": VERSION},
                  "epoch": "e1", "now": rfc3339_ms((self.emitter.clock)())}),
        )
    }

    fn history(&self, params: &Value) -> Result<Value, Fail> {
        if self.stage.load(Ordering::Relaxed) < 1 {
            return Err(Fail::new(
                "READ_ONLY_STAGE",
                "market.history は stage 1 以上で使えます",
            ));
        }
        if params["dataset"].as_str() != Some(DATASET)
            || params["granularity"].as_str() != Some("MIN1")
        {
            return Err(Fail::new(
                "NOT_SUPPORTED",
                format!("宣言しているのは dataset {DATASET} の MIN1 だけです"),
            ));
        }
        let symbol = params["symbol"].as_str().unwrap_or("");
        let Some(pair) = self.pair_of(symbol) else {
            return Err(Fail::new(
                "INVALID_PARAMS",
                format!("宣言した symbols にない通貨ペア: {symbol}"),
            ));
        };
        let from = minute_param(params, "from")?;
        let to = minute_param(params, "to")?;
        if from >= to {
            return Err(Fail::new("INVALID_PARAMS", "from < to にしてください"));
        }
        // 終わった分だけが確定(今の分は、まだ流している途中)。
        let now = self.now_ms();
        let final_through = now - now.rem_euclid(MINUTE_MS);
        let start = from.max(self.first_ms);
        let stop = to.min(start + DAY_MS).min(final_through);
        let mut rows = Vec::new();
        let mut minute = start;
        while minute < stop {
            let (bid, ask) = bar_on(&self.shape, pair, minute, grid_ms(self.tick_ms, self.perf));
            rows.push(json!({"t": rfc3339_ms(minute), "bid": bid, "ask": ask}));
            minute += MINUTE_MS;
        }
        let mut result = json!({"rows": rows, "final_through": rfc3339_ms(final_through)});
        if start < stop && stop < to && stop < final_through {
            result["next_from"] = json!(rfc3339_ms(stop));
        }
        Ok(result)
    }

    /// `subscribe`: `market.quote`(`keys` は通貨ペア。なければ全部)だけを受け、流し始める。
    fn subscribe(self: &Provider, params: &Value) -> Result<Value, Fail> {
        let topics = params["topics"]
            .as_array()
            .ok_or_else(|| Fail::new("INVALID_PARAMS", "topics は配列"))?;
        let (mut granted, mut denied) = (Vec::new(), Vec::new());
        for t in topics {
            let topic = t["topic"].as_str().unwrap_or("");
            if topic != "market.quote" {
                denied.push(json!({"topic": t.get("topic").cloned().unwrap_or_else(|| t.clone()), "reason": "NOT_SUPPORTED"}));
                continue;
            }
            if self.stage.load(Ordering::Relaxed) < 1 {
                denied.push(json!({"topic": topic, "reason": "READ_ONLY_STAGE"}));
                continue;
            }
            let keys: Vec<usize> = match &t["keys"] {
                Value::Null => self.pairs.clone(),
                Value::Array(keys) => keys
                    .iter()
                    .filter_map(Value::as_str)
                    .filter_map(|k| self.pair_of(k))
                    .collect(),
                _ => Vec::new(),
            };
            if keys.is_empty() {
                denied.push(json!({"topic": topic, "reason": "INVALID_PARAMS"}));
                continue;
            }
            let names: Vec<&str> = keys.iter().map(|k| label(*k)).collect();
            {
                let mut wanted = lock(&self.wanted);
                wanted.extend(keys);
                wanted.sort_unstable();
                wanted.dedup();
            }
            self.stream();
            granted.push(json!({"topic": topic, "keys": names}));
        }
        Ok(json!({"granted": granted, "denied": denied}))
    }

    /// 流す糸を(まだなければ)始める。刻みごとに、値の変わった通貨ペアだけを通知にする。
    fn stream(&self) {
        if self.running.swap(true, Ordering::Relaxed) {
            return;
        }
        let (shape, tick_ms) = (self.shape, self.tick_ms);
        let venue = self.venue.clone();
        let perf = self.perf;
        let (emitter, wanted, running) = (
            Arc::clone(&self.emitter),
            Arc::clone(&self.wanted),
            Arc::clone(&self.running),
        );
        std::thread::spawn(move || {
            let mut sent = [None; PAIRS.len()];
            while running.load(Ordering::Relaxed) {
                let now = (emitter.clock)();
                let at = now - now.rem_euclid(tick_ms);
                let pairs = lock(&wanted).clone();
                if perf {
                    // 性能測定: 値が同じでも刻みごとに全部知らせる(実の取引先も約100msごとに送る)。
                    sent = [None; PAIRS.len()];
                }
                for quote in quotes(&shape, &pairs, at, &mut sent) {
                    emitter.emit("market.quote", quote);
                }
                if let Some(venue) = &venue {
                    venue.tick(at);
                }
                let next = at + tick_ms - (emitter.clock)();
                std::thread::sleep(Duration::from_millis(next.clamp(1, tick_ms) as u64));
            }
        });
    }
}

/// 時刻 `at` の通知の中身。`sent` は通貨ペアごとに最後に知らせた値で、同じ値は知らせない。
pub fn quotes(
    shape: &Shape,
    pairs: &[usize],
    at: i64,
    sent: &mut [Option<(i64, i64)>; PAIRS.len()],
) -> Vec<Value> {
    let mut out = Vec::new();
    for &pair in pairs {
        let now = rate(shape, pair, at);
        if sent[pair] == Some(now) {
            continue;
        }
        sent[pair] = Some(now);
        out.push(json!({"symbol": label(pair), "bid": text(pair, now.0),
            "ask": text(pair, now.1), "t": rfc3339_millis(at)}));
    }
    out
}

fn version(text: &str) -> Option<(u32, u32)> {
    let (a, b) = text.split_once('.')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn minute_param(params: &Value, key: &str) -> Result<i64, Fail> {
    let text = params[key]
        .as_str()
        .ok_or_else(|| Fail::new("INVALID_PARAMS", format!("{key} は RFC 3339 の文字列")))?;
    let ms = ms_of(text).ok_or_else(|| {
        Fail::new(
            "INVALID_PARAMS",
            format!("{key} が RFC 3339(UTC、末尾 Z)ではありません"),
        )
    })?;
    if ms.rem_euclid(MINUTE_MS) != 0 {
        return Err(Fail::new(
            "INVALID_PARAMS",
            format!("{key} は分の始まりにしてください"),
        ));
    }
    Ok(ms)
}

/// UTC の RFC 3339(末尾 `Z`、小数秒はミリ秒まで見る)を UNIX のミリ秒に。
fn ms_of(text: &str) -> Option<i64> {
    let secs = qrp_provider::time::parse_rfc3339_utc(text)?;
    let fraction = text.get(19..text.len() - 1).unwrap_or("");
    let digits = fraction.strip_prefix('.').unwrap_or("");
    let millis: i64 = format!("{digits:0<3}").get(..3)?.parse().ok()?;
    Some(secs * 1_000 + millis)
}

/// ミリ秒まで(通知の時刻)。小数の終わりの0は書かない: `2026-11-23T00:00:00.25Z`、
/// ちょうどの秒は `2026-11-23T00:00:00Z`。
fn rfc3339_millis(ms: i64) -> String {
    let whole = qrp_provider::time::format_rfc3339_utc(ms.div_euclid(1_000));
    let fraction = format!("{:03}", ms.rem_euclid(1_000));
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        whole
    } else {
        format!("{}.{fraction}Z", &whole[..19])
    }
}

/// 秒まで(ミリ秒は切り捨て)。`2026-11-23T00:00:00Z`。
fn rfc3339_ms(ms: i64) -> String {
    qrp_provider::time::format_rfc3339_utc(ms.div_euclid(1_000))
}

/// 今の時刻(UTC のミリ秒、システム時計)。
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn is_venue_method(method: &str) -> bool {
    matches!(
        method,
        "accounts.list"
            | "account.balance"
            | "account.positions"
            | "orders.list"
            | "fills.list"
            | "orders.cancel"
            | "orders.place"
            | "market.snapshot"
    )
}

/// `--perf`・`--venue` の宣言: synth-fx の宣言に、にせの約定の口(gmo-fx と同じ形の features)を
/// 足したもの。`perf` なら名前 synth-perf で、刻みごとに全ペアを知らせる。
fn venue_spec(tick_ms: i64, pairs: &[usize], first_ms: i64, perf: bool) -> Value {
    let mut spec = spec(tick_ms, pairs, first_ms);
    let what = if perf {
        spec["provider"]["name"] = json!(PERF_NAME);
        "性能測定用"
    } else {
        "動作確認用"
    };
    spec["connection"]["x-note"] = json!(format!(
        "外へ通信しない。値は時刻の関数で作る合成の値。注文・約定・建玉はこのプロセスの中だけ(再起動で消える)。{what}"
    ));
    spec["features"] = json!({
        "accounts.list": {"x-note": "口座は1つ(synth-perf)。合成の模擬口座だが、QuantsDig の段階の規則で注文まで進めるよう env は PAPER と宣言する"},
        "account.balance": {"fields": ["cash", "buying_power", "net_liquidation"], "source": "auto",
            "x-note": "作りものの残高(1,000万円+決済の損益。円以外のペアの損益は quote 通貨の額のまま足す)"},
        "account.positions": {"source": "auto", "x-note": "建玉ごとに1行(position_id・opened_at・side)"},
        "orders.list": {}, "fills.list": {"x-note": "cursor は無い。全件"}, "orders.cancel": {},
        "orders.place": {
            "position_effects": ["OPEN", "CLOSE"], "close_order": "UNSPECIFIED", "idempotency": "client_id",
            "client_id": {"charset": "ALNUM", "max_len": 36, "reuse_after_s": 86400},
            "min_unit": 1, "odd_lot": true, "partial_fills": false,
            "order_types": [
                {"kind": "MARKET", "session": "CONTINUOUS", "valid": ["IOC"], "venue": "BROKER", "position_effect": "OPEN", "bound": true, "attach": "NONE"},
                {"kind": "LIMIT", "session": "CONTINUOUS", "valid": ["GTC"], "venue": "BROKER", "position_effect": "OPEN", "attach": "AT_ENTRY", "protect": ["STOP", "OCO"]},
                {"kind": "STOP", "session": "CONTINUOUS", "valid": ["GTC"], "venue": "BROKER", "position_effect": "OPEN", "attach": "AT_ENTRY", "protect": ["STOP", "OCO"]},
                {"kind": "MARKET", "session": "CONTINUOUS", "valid": ["IOC"], "venue": "BROKER", "position_effect": "CLOSE", "attach": "NONE"},
                {"kind": "LIMIT", "session": "CONTINUOUS", "valid": ["GTC"], "venue": "BROKER", "position_effect": "CLOSE", "attach": "AFTER_FILL"},
                {"kind": "STOP", "session": "CONTINUOUS", "valid": ["GTC"], "venue": "BROKER", "position_effect": "CLOSE", "attach": "AFTER_FILL"},
                {"kind": "OCO", "session": "CONTINUOUS", "valid": ["GTC"], "venue": "BROKER", "position_effect": "CLOSE", "attach": "AFTER_FILL"}
            ],
            "x-note": "成行は --fill-ms 後の合成のレートで約定。指値・逆指値は流す刻みごとに見る(market.quote を購読している間だけ)。記録の形は gmo-fx と同じ(x-legs・x-fills・x-timing)。stage 2 以上"},
        "events": {"topics": ["market.quote"]}
    });
    spec["markets"]["FX"]["market.snapshot"] = json!({"access": "GRANTED", "max_keys": pairs.len(),
        "rate_limit": "20/s", "x-note": "その時の合成のレート {quotes: [{symbol, bid, ask, t}], as_of}"});
    if perf {
        spec["markets"]["FX"]["market.subscribe"]["x-note"] =
            json!("刻みごとに、値が同じでも全ペアを通知 market.quote {symbol, bid, ask, t} にする");
    }
    spec["terms"]["storable"]["conditions"] = json!([format!(
        "{what}にだけ使う(値は作りもので、実在の相場ではない)"
    )]);
    spec
}

/// 通貨ペア `pair` の銘柄の宣言(`instruments` の1つ。キー・表示名・基準と相手・価格の桁・最小の刻み・
/// pip・合成の印)。桁・刻み・pip は `text()` と同じ規則(名前が `_JPY` で終われば3桁、ほかは5桁)で、
/// pip は刻みの10倍。`XTS_JPY` だけ表示名が DIG/JPY。
fn instrument(pair: usize) -> Value {
    let key = label(pair);
    let (base, quote) = key.split_once('_').unwrap_or((key, ""));
    let (digits, tick, pip) = if key.ends_with("_JPY") {
        (3, "0.001", "0.01")
    } else {
        (5, "0.00001", "0.0001")
    };
    let display = if key == "XTS_JPY" {
        "DIG/JPY".to_string()
    } else {
        format!("{base}/{quote}")
    };
    json!({"key": key, "display": display, "base": if key == "XTS_JPY" { "DIG" } else { base },
        "quote": quote, "price_digits": digits, "tick": tick, "pip": pip, "synthetic": true})
}

fn spec(tick_ms: i64, pairs: &[usize], first_ms: i64) -> Value {
    let symbols: Vec<&str> = pairs.iter().map(|&p| label(p)).collect();
    // 架空のペアを流す構成(`--pairs` に架空の通貨どうしのペアがある)だけ、銘柄の宣言 `instruments` を足す。
    // 既定の14本と DIG/JPY 単独の宣言は、今までと同じ(宣言のない提供元と同じに読まれる)。
    let instruments: Option<Vec<Value>> = pairs
        .iter()
        .any(|&p| p >= universe::FIRST)
        .then(|| pairs.iter().map(|&p| instrument(p)).collect());
    let condition = ["撮影と動作確認にだけ使う(値は作りもので、実在の相場ではない)"];
    let mut spec = json!({
        "provider": {"name": NAME, "version": VERSION},
        "protocol": {"min": "0.2", "max": "0.2"},
        "kind": "external",
        "execution": "SIMULATED",
        "x-synthetic": true,
        "connection": {"always_on": true,
            "x-note": "外へ通信しない。値は時刻の関数で作る合成の値。口座・注文は持たない"},
        "limits": {"rate_limit": "20/s"},
        "features": {
            "events": {"topics": ["market.quote"]}
        },
        "markets": {
            "FX": {
                "market.subscribe": {"access": "GRANTED",
                    "kinds": {"quote": {"access": "GRANTED", "throttle_ms": tick_ms}},
                    "x-note": "刻みごとに、値の変わった通貨ペアを通知 market.quote {symbol, bid, ask, t} にする"},
                "market.history": {
                    "access": "GRANTED", "rate_limit": "20/s",
                    "datasets": [{
                        "id": DATASET, "shape": "bar", "class": "FX", "symbols": symbols,
                        "granularity": {"MIN1": {"from": rfc3339_ms(first_ms), "max_span_s": 86400}},
                        "sides": ["BID", "ASK"], "fields": [],
                        "access": "GRANTED", "rate_limit": "20/s",
                        "x-note": "合成の値。1回で1日分まで、続きは next_from。週末も値がある"
                    }]
                }
            }
        },
        "terms": {
            "compute_ok": "YES",
            "storable": {"value": "CONDITIONAL", "conditions": condition},
            "retention_days": null,
            "delete_on_cancel": "NONE",
            "redistribute": "YES",
            "ai_use": "YES",
            "source": [{"document": "examples/provider-synth-fx/README.md", "level": "TEXT",
                "note": "取得元は無い(このプロセスが作る値)。条件は、実在の相場の値と取り違えないためのもの"}]
        }
    });
    if let Some(instruments) = instruments {
        spec["markets"]["FX"]["market.history"]["datasets"][0]["instruments"] = json!(instruments);
    }
    spec
}

/// プロバイダとして動く: 標準入力の要求に標準出力で答え、`shutdown` か入力の終わりで戻る。
/// `args` は起動の引数(プログラム名を除く)。戻り値はプロセスの終了コード(引数の誤りは 2)。
pub fn run(args: &[String]) -> i32 {
    let cfg = match parse_args(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("synth-fx: {e}");
            return 2;
        }
    };
    let provider = Provider {
        shape: cfg.shape,
        tick_ms: cfg.tick_ms,
        perf: cfg.perf,
        venue: cfg.venue.then(|| Arc::new(venue::Venue::new(cfg.shape))),
        fill_ms: cfg.fill_ms,
        pairs: cfg.pairs.clone(),
        first_ms: cfg.first_ms,
        stage: AtomicU8::new(0),
        emitter: Arc::new(Emitter {
            out: Mutex::new((Box::new(std::io::stdout()), 0)),
            clock: Box::new(now_ms),
        }),
        wanted: Arc::new(Mutex::new(Vec::new())),
        running: Arc::new(AtomicBool::new(false)),
    };
    eprintln!(
        "{}: 起動(合成の値。種 {}、速さ {}、揺れ {}、間隔 {} ms、{} ペア{})",
        if cfg.perf { PERF_NAME } else { NAME },
        cfg.shape.seed,
        cfg.shape.speed as f64 / MILLI as f64,
        cfg.shape.swing as f64 / MILLI as f64,
        cfg.tick_ms,
        cfg.pairs.len(),
        if cfg.venue {
            format!("、にせの約定の口、約定まで {} ms", cfg.fill_ms)
        } else {
            String::new()
        }
    );
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if !provider.handle(&line) {
            break;
        }
    }
    0
}
