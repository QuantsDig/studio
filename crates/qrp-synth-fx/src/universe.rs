//! 架空の通貨どうしの連動を持つ合成の相場(複数ペアの構成)。
//!
//! DIG/JPY(`XTS_JPY`)のほかに、架空の通貨 10 個の円建て 10 本と、架空どうしのクロス 2 本を作る。
//! 値は時刻の関数で、整数だけで計算する(機械によらず同じ値)。
//!
//! - **共通の要因**: DIG の動き(`XTS_JPY` の波の和そのもの。DIG/JPY の値は変わらない)・全体の
//!   リスク要因・円の要因。通貨ごとに掛ける重み `β`(千分の1、負は逆行)が違うので、連動も逆行も写しにならない。
//! - **固有の動き**: 通貨ごとの別の波の和。大きさは `own`。
//! - **型**: 波の周期ごとの重みを替えて作る(トレンド=長い波を強く、レンジ=長い波を弱く)。
//!   急変・戻りは、時刻から決まる段差(立ち上がりは20秒、そのあと戻る)を足す。
//!   型の割り当ては表 [`CURRENCIES`] の `style` で決める(名前では決めない)。向きと起きる時刻は種と時刻で決まる。
//! - **クロス**は円建ての値の割り算で作る。だから三角の関係(`A/B × B/円 = A/円`)は丸めの範囲で合う。
//! - **細かい揺れ**: 流れるレートが毎秒3回以上、ペアごとにずれて変わるよう、短い波(約0.2〜0.5秒)を足す。
//!   大きさは波ごとに値の刻み 3 個まで(足の高安に足されるのは刻み数個)。DIG/JPY にも、この構成の時だけ足す。

use crate::{
    GRID_MS, MID_UNIT, MILLI, PAIRS, SIGMA_OF, SIGMA_PER, Shape, WAVES, lattice, mix, wave_sum,
};

/// `PAIRS` の中で、架空の通貨ペアが始まる位置(`XTS_JPY` の次)。
pub const FIRST: usize = 15;

/// 値の動き方の型。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    /// 重みは基本のまま。
    Plain,
    /// 30分より長い波を強める(一方向に進みやすい)。
    Trend,
    /// 2時間より長い波を弱め、30秒〜30分の波を強める(帯の中を行き来する)。
    Range,
    /// まれに20秒で段差が立ち上がり、約4時間かけて戻る。
    Shock,
    /// まれに20秒で段差が立ち上がり、約20分で戻る。
    Rebound,
}

/// 架空の通貨1つ(円での値の作り方)。
pub struct Currency {
    /// 円での水準(円の1000分の1=値の刻みの数)。
    pub level: i64,
    /// DIG・全体のリスク・円の要因への重み(千分の1。負は逆行)。
    pub beta: [i64; 3],
    /// 固有の動きの重み(千分の1)。
    pub own: i64,
    /// 全体の大きさ(千分の1)。
    pub amp: i64,
    pub style: Style,
}

pub const CURRENCIES: [Currency; 10] = [
    cur(132_400, [800, 300, 0], 400, 1_000, Style::Plain),
    cur(87_650, [-800, -200, 0], 400, 1_000, Style::Plain),
    cur(211_300, [0, 200, 0], 700, 1_000, Style::Trend),
    cur(54_800, [0, 0, 0], 900, 1_000, Style::Range),
    cur(163_900, [100, 100, 0], 500, 1_000, Style::Shock),
    cur(118_200, [350, 150, 0], 250, 600, Style::Plain),
    cur(76_300, [0, -100, 0], 700, 1_000, Style::Trend),
    cur(94_100, [600, 500, 200], 500, 1_000, Style::Plain),
    cur(241_700, [0, 0, 0], 400, 1_000, Style::Rebound),
    cur(68_500, [0, 0, 0], 1_000, 1_000, Style::Plain),
];

const fn cur(level: i64, beta: [i64; 3], own: i64, amp: i64, style: Style) -> Currency {
    Currency {
        level,
        beta,
        own,
        amp,
        style,
    }
}

/// 架空のペア(`PAIRS` の `FIRST` から)の中身。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Member {
    /// `通貨/JPY`。
    Jpy(usize),
    /// `分子/分母`(2つの架空の通貨の円建ての値の割り算)。
    Cross(usize, usize),
}

/// `PAIRS[FIRST + i]` の中身。並びは `PAIRS` と同じ。
pub const MEMBERS: [Member; 12] = [
    Member::Jpy(0),      // LUM_JPY  連動
    Member::Jpy(1),      // VRX_JPY  逆行
    Member::Jpy(2),      // ZNR_JPY  トレンド
    Member::Jpy(3),      // KOV_JPY  レンジ
    Member::Jpy(4),      // NVA_JPY  急変
    Member::Jpy(5),      // ORX_JPY  連動(小さめ)
    Member::Jpy(6),      // PYX_JPY  トレンド
    Member::Cross(1, 0), // VRX_LUM  逆行(大きめ)
    Member::Cross(3, 5), // KOV_ORX  レンジ
    Member::Jpy(7),      // TLR_JPY  連動
    Member::Jpy(8),      // WEV_JPY  急変の後の戻り
    Member::Jpy(9),      // QIN_JPY  固有の動き
];

/// 架空のペアの水準と BID・ASK の差(値の刻みの数)を、`PAIRS` に並べる形で返す。
/// 円建ては刻み 0.001、クロスは 0.00001。クロスの水準は、2つの通貨の円での水準の比。
pub const fn pair_row(i: usize) -> (&'static str, i64, i64) {
    const NAMES: [&str; 12] = [
        "LUM_JPY", "VRX_JPY", "ZNR_JPY", "KOV_JPY", "NVA_JPY", "ORX_JPY", "PYX_JPY", "VRX_LUM",
        "KOV_ORX", "TLR_JPY", "WEV_JPY", "QIN_JPY",
    ];
    const SPREADS: [i64; 12] = [4, 7, 12, 9, 10, 6, 8, 5, 6, 5, 14, 11];
    let level = match MEMBERS[i] {
        Member::Jpy(c) => CURRENCIES[c].level,
        Member::Cross(a, b) => {
            (CURRENCIES[a].level * 100_000 + CURRENCIES[b].level / 2) / CURRENCIES[b].level
        }
    };
    (NAMES[i], level, SPREADS[i])
}

/// 架空のペアだけに足す、長い波(約90日・1年・4年)の周期と大きさ。`WAVES` の続きとして、
/// 数か月〜数年の大きな上げ下げを作る(DIG/JPY には足さない=値が変わるため)。大きさは
/// 周期の平方根の比より小さく取る(4年の幅が水準の1〜2割になるように)。
const LONG_WAVES: [(i64, i64); 3] = [
    (7_776_000_000, 54_000_000),
    (31_536_000_000, 108_000_000),
    (126_144_000_000, 180_000_000),
];

/// 長い波の和(`wave_sum` と同じ単位)。`id` は要因・通貨ごとの列。
fn long_sum(shape: &Shape, id: usize, ms: i64, weights: &[i64; 3]) -> i128 {
    let t = ms as i128 * shape.speed as i128;
    let mut sum: i128 = 0;
    for (k, &(period, _)) in LONG_WAVES.iter().enumerate() {
        let span = period as i128 * MILLI as i128;
        let (i, part) = (t.div_euclid(span), t.rem_euclid(span));
        let a = lattice(shape.seed, id, WAVES.len() + k, i as i64) as i128;
        let b = lattice(shape.seed, id, WAVES.len() + k, i as i64 + 1) as i128;
        sum += ((a * span + (b - a) * part) * weights[k] as i128).div_euclid(span);
    }
    sum
}

/// 型ごとの、長い波の重み: トレンドは少し強く、レンジは帯から出ないよう弱く。
fn long_weights(style: Style) -> [i64; 3] {
    LONG_WAVES.map(|(_, weight)| match style {
        Style::Trend => weight * 3 / 2,
        Style::Range => weight / 6,
        _ => weight,
    })
}

/// `wave_sum` と同じ波の和で、波ごとの格子の位置を `id` で決まる量だけずらしたもの。同じ周期の波の
/// 折れ点が、通貨どうしで同じ時刻に揃わない(長い波を強めた型の山と谷が重ならない)。
fn wave_sum_shifted(shape: &Shape, id: usize, ms: i64, weights: &[i64; 12]) -> i128 {
    let t0 = ms as i128 * shape.speed as i128;
    let mut sum: i128 = 0;
    for (octave, &(period, _)) in WAVES.iter().enumerate() {
        let span = period as i128 * MILLI as i128;
        let shift = (mix(shape.seed ^ ((id as u64) << 20) ^ ((octave as u64) << 52)) as i128)
            .rem_euclid(span);
        let t = t0 + shift;
        let (i, part) = (t.div_euclid(span), t.rem_euclid(span));
        let a = lattice(shape.seed, id, octave, i as i64) as i128;
        let b = lattice(shape.seed, id, octave, i as i64 + 1) as i128;
        sum += ((a * span + (b - a) * part) * weights[octave] as i128).div_euclid(span);
    }
    sum
}

/// 波の和を作る時の、周期ごとの重み(基本は `WAVES`)。
fn weights(style: Style) -> [i64; 12] {
    let mut w = WAVES.map(|(_, weight)| weight);
    for (k, &(period, _)) in WAVES.iter().enumerate() {
        w[k] = match style {
            Style::Trend if period >= 1_800_000 => w[k] * 2,
            // 型の波が大きいぶん、細かい揺れも同じ割合で重ねる(線がなめらかすぎないように)。
            Style::Trend if period <= 480_000 => w[k] * 3,
            Style::Rebound if period <= 480_000 => w[k] * 4,
            Style::Shock if period <= 480_000 => w[k] * 3,
            Style::Range if period >= 7_200_000 => w[k] / 6,
            Style::Range if (30_000..=1_800_000).contains(&period) => w[k] * 2,
            _ => w[k],
        };
    }
    w
}

/// 要因の波の和に使う番号(`lattice` の `pair` の欄)。0〜14 は `PAIRS` の位置(DIG は 14)で、
/// ここから先は要因・通貨ごとの別の列。
pub const DIG: usize = 14;
const ID_DIG: usize = DIG;
const ID_RISK: usize = 1_001;
const ID_YEN: usize = 1_002;
const ID_OWN: usize = 2_000;
const ID_SHOCK: usize = 3_000;
const ID_MICRO: usize = 4_000;

/// 時刻 `ms` に、速さ(`--speed`)を掛けた「相場の中の時刻」(千分の1ミリ秒を切り捨てたミリ秒)。
fn market_ms(shape: &Shape, ms: i64) -> i64 {
    ((ms as i128 * shape.speed as i128).div_euclid(MILLI as i128)) as i64
}

/// 急変・戻りの段差を起こす枠(相場の時刻)の長さ。
pub(crate) const CELL_MS: i64 = 7_200_000;

/// 0〜100万(ppm)の `x` のなめらかな立ち上がり(`3x² − 2x³`)。
fn smooth(x: i128) -> i128 {
    (3 * x * x * 1_000_000 - 2 * x * x * x) / 1_000_000_000_000
}

/// 段差の形(0〜1.25 倍。ppm)。`dt` は起きてからの相場のミリ秒。
/// - 急変(`Shock`): 4分かけて 1.25 まで上がり、2分で 1.0 へ小さく戻り、そのあと約4時間かけて
///   だんだん緩く(`(1−x)²`)0 へ戻る。
/// - 戻り(`Rebound`): 2分かけて 1.0 まで上がり、約20分で、初めは速くだんだん緩く(`(1−x)³`)0 へ戻る。
fn event_profile(style: Style, dt: i64) -> i128 {
    let (rise, fall) = match style {
        Style::Shock => (240_000_i64, 14_400_000_i64),
        Style::Rebound => (120_000, 1_200_000),
        _ => return 0,
    };
    let ppm = |num: i64, den: i64| (num as i128 * 1_000_000 / den as i128).clamp(0, 1_000_000);
    if style == Style::Shock {
        let top = 1_250_000;
        if dt < rise {
            return top * smooth(ppm(dt, rise)) / 1_000_000;
        }
        let pull = rise / 2;
        if dt < rise + pull {
            return top - 250_000 * smooth(ppm(dt - rise, pull)) / 1_000_000;
        }
        let x = ppm(dt - rise - pull, fall);
        let left = 1_000_000 - x;
        return left * left / 1_000_000;
    }
    if dt < rise {
        return smooth(ppm(dt, rise));
    }
    let left = 1_000_000 - ppm(dt - rise, fall);
    left * left / 1_000_000 * left / 1_000_000
}

/// 通貨 `c` の、時刻 `ms` の段差(波の和と同じ単位 `2^40` を 1 とした値)。
pub(crate) fn shock_sum(shape: &Shape, c: usize, style: Style, ms: i64) -> i128 {
    let (length, percent, low, spread) = match style {
        Style::Shock => (240_000 + 120_000 + 14_400_000_i64, 45_u64, 8_u64, 14_u64),
        Style::Rebound => (120_000 + 1_200_000, 60, 15, 25),
        _ => return 0,
    };
    let t = market_ms(shape, ms);
    let cell = t.div_euclid(CELL_MS);
    let mut sum: i128 = 0;
    // 戻りの終わりまで届く、前の枠も見る。
    let back = 1 + length / CELL_MS;
    for k in (cell - back)..=cell {
        let h = mix(mix(shape.seed ^ ((ID_SHOCK + c) as u64) << 32) ^ k as u64);
        if h % 100 >= percent {
            continue;
        }
        let start = k * CELL_MS + ((h >> 8) % CELL_MS as u64) as i64;
        let dt = t - start;
        if dt < 0 {
            continue;
        }
        let size = (low + (h >> 40) % spread) as i128;
        let signed = if (h >> 7) & 1 == 0 { size } else { -size };
        sum += signed * (1_i128 << 40) * event_profile(style, dt) / 1_000_000;
    }
    sum
}

/// 通貨 `c` の、時刻 `ms` の円での値(値の刻みの `1 / MID_UNIT`)。細かい揺れは含まない。
fn jpy_value(shape: &Shape, c: usize, ms: i64) -> i128 {
    let cur = &CURRENCIES[c];
    let w = weights(cur.style);
    let base = WAVES.map(|(_, weight)| weight);
    let dig = wave_sum(shape, ID_DIG, ms, &base);
    let risk = wave_sum(shape, ID_RISK, ms, &base);
    let yen = wave_sum(shape, ID_YEN, ms, &base);
    let long = LONG_WAVES.map(|(_, weight)| weight);
    let risk = risk + long_sum(shape, ID_RISK, ms, &long);
    let yen = yen + long_sum(shape, ID_YEN, ms, &long);
    let own = if cur.style == Style::Trend {
        wave_sum_shifted(shape, ID_OWN + c, ms, &w)
    } else {
        wave_sum(shape, ID_OWN + c, ms, &w)
    } + long_sum(shape, ID_OWN + c, ms, &long_weights(cur.style));
    let mut sum = (cur.beta[0] as i128 * dig
        + cur.beta[1] as i128 * risk
        + cur.beta[2] as i128 * yen
        + cur.own as i128 * own)
        .div_euclid(MILLI as i128);
    sum = sum * cur.amp as i128 / MILLI as i128 + shock_sum(shape, c, cur.style, ms);
    // `mid` と同じ式(水準は値の刻みの数)。
    let level = cur.level as i128;
    let away = (level * shape.swing as i128 * SIGMA_PER * sum)
        .div_euclid(MILLI as i128 * SIGMA_OF * (1i128 << 30));
    level * MID_UNIT as i128 + away
}

/// ペア `pair`(`PAIRS` の位置、`FIRST` 以上)の細かい揺れ(値の刻みの `1 / MID_UNIT`)。
/// 周期の違う2つの短い波で、位相と周期はペアと種で決まる(全ペアが同じ瞬間には揃わない)。
pub(crate) fn micro(shape: &Shape, pair: usize, ms: i64) -> i128 {
    let mut sum: i128 = 0;
    for octave in 0..2usize {
        let h = mix(shape.seed ^ ((pair as u64) << 24) ^ ((octave as u64 + 1) << 56));
        let period = 220 + 140 * octave as i64 + (h % 90) as i64;
        let shift = ((h >> 20) % 100_000) as i64;
        let t = market_ms(shape, ms) + shift;
        let (i, part) = (t.div_euclid(period), t.rem_euclid(period));
        let id = ID_MICRO + octave;
        let (a, b) = (
            lattice(shape.seed, pair, id, i) as i128,
            lattice(shape.seed, pair, id, i + 1) as i128,
        );
        // 格子は ±2^24。3 刻みぶん(3 × MID_UNIT)を最大にする。
        sum += (a * period as i128 + (b - a) * part as i128) * 3 * MID_UNIT as i128
            / (period as i128 * (1i128 << 24));
    }
    sum
}

/// 架空のペアの中値(`mid` と同じ単位)。
pub fn mid(shape: &Shape, pair: usize, ms: i64) -> i64 {
    let (_, level, _) = PAIRS[pair];
    let value = match MEMBERS[pair - FIRST] {
        Member::Jpy(c) => jpy_value(shape, c, ms),
        Member::Cross(a, b) => {
            let (la, lb) = (
                CURRENCIES[a].level as i128 * MID_UNIT as i128,
                CURRENCIES[b].level as i128 * MID_UNIT as i128,
            );
            let (va, vb) = (jpy_value(shape, a, ms), jpy_value(shape, b, ms));
            // 水準 × (va / la) / (vb / lb)
            level as i128 * MID_UNIT as i128 * va * lb / (la * vb)
        }
    };
    (value + micro(shape, pair, ms)) as i64
}

/// `GRID_MS` を使う側の確認用(足の高安は 250 ミリ秒ごとの値で決まる)。
pub const _GRID: i64 = GRID_MS;

/// `--pairs` に書ける組の名前: `set3`(円建て3本)・`set9`(DIG/JPY 込み9本)・`set13`(DIG/JPY 込み全部)。
pub fn set(name: &str) -> Option<Vec<usize>> {
    let dig = DIG;
    let at = |i: usize| FIRST + i;
    match name {
        "set3" => Some(vec![at(0), at(1), at(2)]),
        "set9" => Some(vec![
            dig,
            at(0),
            at(1),
            at(2),
            at(3),
            at(4),
            at(5),
            at(6),
            at(7),
        ]),
        "set13" => Some(
            std::iter::once(dig)
                .chain(FIRST..FIRST + MEMBERS.len())
                .collect(),
        ),
        _ => None,
    }
}
