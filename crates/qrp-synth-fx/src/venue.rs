//! 性能測定用のにせの取引先(`--perf` のときだけ)。
//!
//! - 注文・約定・建玉はこのプロセスの中だけに持つ(再起動で消える)。外へは何も送らない。
//! - 約定は合成のレート([`crate::rate`])で決める。成行は受けてから `--fill-ms` 後のレート、
//!   指値・逆指値は刻みごとに見て、届いたら約定する。
//! - 記録の形は gmo-fx(provider.md §4.3・§4.6)にそろえる: `x-legs`・`x-fills`・`x-timing`・
//!   `x-broker_status`。QRP の同じ道(手動の注文・自動の注文)をそのまま通すため。
//! - 口座は1つ(`synth-perf`)。QRP の段階の規則で注文まで進めるよう `env` は `PAPER` と宣言する
//!   (中身は合成の模擬口座。`spec` の注記に書く)。

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::{Fail, PAIRS, Shape, lock, ms_of, rate, rfc3339_millis};

pub const ACCOUNT: &str = "synth-perf";
/// 合成の口座の最初の残高(円)。作りもの。
const CASH: i64 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Buy,
    Sell,
}

impl Side {
    fn of(text: &str) -> Option<Side> {
        match text {
            "BUY" => Some(Side::Buy),
            "SELL" => Some(Side::Sell),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Side::Buy => "BUY",
            Side::Sell => "SELL",
        }
    }
    fn other(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Market,
    Limit,
    Stop,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Market => "MARKET",
            Kind::Limit => "LIMIT",
            Kind::Stop => "STOP",
        }
    }
}

/// 1本の脚。状態は GMO の言葉(`WAITING`=親の約定待ち、`ORDERED`、`EXECUTED`、`CANCELED`、`EXPIRED`)。
#[derive(Clone, Debug)]
struct Leg {
    role: &'static str,
    id: u64,
    kind: Kind,
    side: Side,
    open: bool,
    /// 値(刻みの数)。成行は None。
    price: Option<i64>,
    /// 成行の端(買いはこれ以下、売りはこれ以上でだけ成立)。
    bound: Option<i64>,
    status: &'static str,
    /// 決済の脚が減らす建玉(`id`, 数量)。新規の脚の約定で決まる。
    closes: Vec<(u64, u64)>,
}

#[derive(Clone, Debug)]
struct Order {
    client_id: String,
    pair: usize,
    quantity: u64,
    request: Value,
    legs: Vec<Leg>,
    fills: Vec<Value>,
    reason: Option<&'static str>,
    received_ms: i64,
    answered_ms: i64,
    updated_ms: i64,
}

#[derive(Clone, Debug)]
struct Position {
    id: u64,
    pair: usize,
    side: Side,
    quantity: u64,
    price: i64,
    opened_ms: i64,
}

#[derive(Default)]
struct Book {
    next_id: u64,
    orders: BTreeMap<String, Order>,
    positions: BTreeMap<u64, Position>,
    fills: Vec<Value>,
    /// 決済の損益の合計(刻みの値×数量を、各ペアの quote 通貨の額に直したもの。円に換算しない)。
    realized: f64,
}

pub struct Venue {
    shape: Shape,
    book: Mutex<Book>,
}

fn steps_of(pair: usize, text: &str) -> Option<i64> {
    if !text.bytes().all(|b| b.is_ascii_digit() || b == b'.') || text.is_empty() {
        return None;
    }
    let digits = if PAIRS[pair].0.ends_with("_JPY") {
        3
    } else {
        5
    };
    let value: f64 = text.parse().ok()?;
    Some((value * 10f64.powi(digits)).round() as i64)
}

fn step_value(pair: usize) -> f64 {
    if PAIRS[pair].0.ends_with("_JPY") {
        0.001
    } else {
        0.00001
    }
}

fn quantity_of(v: &Value) -> Option<u64> {
    v.as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| v.as_u64())
        .filter(|q| *q > 0)
}

fn valid_client_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 36 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn state_of(status: &str, filled: u64, size: u64) -> &'static str {
    match status {
        "EXECUTED" if filled < size && filled > 0 => "PARTIALLY_FILLED",
        "EXECUTED" => "FILLED",
        "CANCELED" => "CANCELLED",
        "EXPIRED" => "EXPIRED",
        "WAITING" | "ORDERED" => "PENDING",
        _ => "UNKNOWN",
    }
}

fn ms_text(ms: i64) -> String {
    rfc3339_millis(ms)
}

impl Venue {
    pub fn new(shape: Shape) -> Venue {
        Venue {
            shape,
            book: Mutex::new(Book {
                next_id: 1,
                ..Book::default()
            }),
        }
    }

    pub fn accounts(&self, now: i64) -> Value {
        json!({"accounts": [{"account": ACCOUNT, "label": "合成の模擬口座(性能測定)", "env": "PAPER",
            "currencies": ["JPY"], "base_currency": "JPY", "trade_access": {"FX": "GRANTED"}}],
            "as_of": ms_text(now)})
    }

    pub fn balance(&self, now: i64) -> Value {
        let book = lock(&self.book);
        let cash = format!("{:.0}", CASH as f64 + book.realized);
        json!({"balances": [{"currency": "JPY", "cash": cash, "buying_power": cash, "net_liquidation": cash}],
            "as_of": ms_text(now), "method": "auto"})
    }

    pub fn positions(&self, now: i64) -> Value {
        let book = lock(&self.book);
        let rows: Vec<Value> = book
            .positions
            .values()
            .map(|p| {
                json!({"instrument": {"market": "FX", "symbol": PAIRS[p.pair].0},
                    "quantity": p.quantity.to_string(), "avg_price": crate::text(p.pair, p.price),
                    "currency": "JPY", "position_id": p.id.to_string(),
                    "opened_at": ms_text(p.opened_ms), "side": p.side.name()})
            })
            .collect();
        json!({"positions": rows, "as_of": ms_text(now)})
    }

    pub fn fills(&self, params: &Value) -> Value {
        let book = lock(&self.book);
        let day = params["day"].as_str();
        let rows: Vec<Value> = book
            .fills
            .iter()
            .filter(|f| day.is_none_or(|d| jst_day(&f["at"]).as_deref() == Some(d)))
            .cloned()
            .collect();
        json!({"fills": rows})
    }

    pub fn list(&self, params: &Value, now: i64) -> Value {
        let book = lock(&self.book);
        let day = params["day"].as_str();
        let orders: Vec<Value> = book
            .orders
            .values()
            .filter(|o| {
                params["client_id"]
                    .as_str()
                    .is_none_or(|id| o.client_id == id)
            })
            .filter(|o| {
                day.is_none_or(|d| jst_day(&json!(ms_text(o.updated_ms))).as_deref() == Some(d))
            })
            .map(record)
            .collect();
        json!({"orders": orders, "as_of": ms_text(now)})
    }

    pub fn cancel(&self, params: &Value, now: i64) -> Result<Value, Fail> {
        let id = params["client_id"].as_str().unwrap_or("");
        let mut book = lock(&self.book);
        let order = book
            .orders
            .get_mut(id)
            .ok_or_else(|| Fail::new("CANCEL_NOT_ALLOWED", "この client_id の注文はありません"))?;
        let mut any = false;
        for leg in &mut order.legs {
            if matches!(leg.status, "WAITING" | "ORDERED") {
                leg.status = "CANCELED";
                any = true;
            }
        }
        if !any {
            return Err(Fail::new("CANCEL_NOT_ALLOWED", "取り消せる脚がありません"));
        }
        order.reason = Some("USER");
        order.updated_ms = now;
        Ok(record(order))
    }

    /// `orders.place`。受けた時刻 `received` と、成行を約定させる時刻 `fill_at`(`--fill-ms` 後)。
    pub fn place(&self, params: &Value, received: i64, fill_at: i64) -> Result<Value, Fail> {
        let bad = |m: &str| Fail::new("ORDER_NOT_ALLOWED", m.to_string());
        let client_id = params["client_id"].as_str().unwrap_or("");
        if !valid_client_id(client_id) {
            return Err(bad("client_id は半角英数字 36 文字まで"));
        }
        if let Some(known) = lock(&self.book).orders.get(client_id) {
            return Ok(record(known));
        }
        if params["account"].as_str().is_some_and(|a| a != ACCOUNT) {
            return Err(Fail::new("ACCOUNT_AMBIGUOUS", "口座は synth-perf だけです"));
        }
        let symbol = params["instrument"]["symbol"].as_str().unwrap_or("");
        let pair = PAIRS
            .iter()
            .position(|p| p.0 == symbol)
            .ok_or_else(|| bad("知らない通貨ペアです"))?;
        let side = Side::of(params["side"].as_str().unwrap_or(""))
            .ok_or_else(|| bad("side は BUY か SELL"))?;
        let quantity = quantity_of(&params["quantity"]);
        let kind_text = params["order_type"]["kind"].as_str().unwrap_or("");
        let price = |v: &Value, key: &str| -> Result<Option<i64>, Fail> {
            match v[key].as_str() {
                None => Ok(None),
                Some(t) => steps_of(pair, t)
                    .map(Some)
                    .ok_or_else(|| bad(&format!("{key} は10進の文字列"))),
            }
        };
        let order_type = &params["order_type"];
        let mut book = lock(&self.book);
        let mut next = || {
            let id = book.next_id;
            book.next_id += 1;
            id
        };
        let leg = |role, id, kind, side, open, price, status| Leg {
            role,
            id,
            kind,
            side,
            open,
            price,
            bound: None,
            status,
            closes: Vec::new(),
        };
        let (legs, quantity) = match params["position_effect"].as_str() {
            Some("OPEN") => {
                let q = quantity.ok_or_else(|| bad("quantity は正の整数"))?;
                let protect = &params["protect"];
                let mut entry = match kind_text {
                    "MARKET" => {
                        if !protect.is_null() {
                            return Err(bad("成行の新規に protect は付けられません"));
                        }
                        let mut l = leg("entry", next(), Kind::Market, side, true, None, "ORDERED");
                        l.bound = price(order_type, "bound")?;
                        l
                    }
                    "LIMIT" => leg(
                        "entry",
                        next(),
                        Kind::Limit,
                        side,
                        true,
                        Some(
                            price(order_type, "price")?
                                .ok_or_else(|| bad("LIMIT は price が要ります"))?,
                        ),
                        "ORDERED",
                    ),
                    "STOP" => leg(
                        "entry",
                        next(),
                        Kind::Stop,
                        side,
                        true,
                        Some(
                            price(order_type, "stop_price")?
                                .ok_or_else(|| bad("STOP は stop_price が要ります"))?,
                        ),
                        "ORDERED",
                    ),
                    _ => return Err(bad("新規は MARKET・LIMIT・STOP")),
                };
                entry.role = if protect.is_null() { "main" } else { "entry" };
                let mut legs = vec![entry];
                match protect["kind"].as_str() {
                    None if protect.is_null() => {}
                    Some("STOP") => {
                        let stop = price(protect, "stop_price")?
                            .ok_or_else(|| bad("protect STOP は stop_price が要ります"))?;
                        legs.push(leg(
                            "stop_loss",
                            next(),
                            Kind::Stop,
                            side.other(),
                            false,
                            Some(stop),
                            "WAITING",
                        ));
                    }
                    Some("OCO") => {
                        let stop = price(protect, "stop_price")?
                            .ok_or_else(|| bad("protect OCO は stop_price が要ります"))?;
                        let take = price(protect, "limit_price")?
                            .ok_or_else(|| bad("protect OCO は limit_price が要ります"))?;
                        legs.push(leg(
                            "take_profit",
                            next(),
                            Kind::Limit,
                            side.other(),
                            false,
                            Some(take),
                            "WAITING",
                        ));
                        legs.push(leg(
                            "stop_loss",
                            next(),
                            Kind::Stop,
                            side.other(),
                            false,
                            Some(stop),
                            "WAITING",
                        ));
                    }
                    _ => return Err(bad("protect.kind は STOP か OCO")),
                }
                (legs, q)
            }
            Some("CLOSE") => {
                if !params["protect"].is_null() {
                    return Err(bad("決済の注文に protect は付けられません"));
                }
                let mut closes = Vec::new();
                for p in params["close"]["positions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    let id = p["id"]
                        .as_str()
                        .and_then(|t| t.parse::<u64>().ok())
                        .ok_or_else(|| bad("close.positions[].id は数"))?;
                    let q = quantity_of(&p["quantity"])
                        .ok_or_else(|| bad("close.positions[].quantity は正の整数"))?;
                    closes.push((id, q));
                }
                let q = if closes.is_empty() {
                    quantity.ok_or_else(|| bad("quantity は正の整数(または close.positions)"))?
                } else {
                    closes.iter().map(|c| c.1).sum()
                };
                let mut legs = match kind_text {
                    "MARKET" => {
                        let mut l = leg("main", next(), Kind::Market, side, false, None, "ORDERED");
                        l.bound = price(order_type, "bound")?;
                        vec![l]
                    }
                    "LIMIT" => vec![leg(
                        "main",
                        next(),
                        Kind::Limit,
                        side,
                        false,
                        Some(
                            price(order_type, "price")?
                                .ok_or_else(|| bad("LIMIT は price が要ります"))?,
                        ),
                        "ORDERED",
                    )],
                    "STOP" => vec![leg(
                        "main",
                        next(),
                        Kind::Stop,
                        side,
                        false,
                        Some(
                            price(order_type, "stop_price")?
                                .ok_or_else(|| bad("STOP は stop_price が要ります"))?,
                        ),
                        "ORDERED",
                    )],
                    "OCO" => vec![
                        leg(
                            "take_profit",
                            next(),
                            Kind::Limit,
                            side,
                            false,
                            Some(
                                price(order_type, "limit_price")?
                                    .ok_or_else(|| bad("OCO は limit_price が要ります"))?,
                            ),
                            "ORDERED",
                        ),
                        leg(
                            "stop_loss",
                            next(),
                            Kind::Stop,
                            side,
                            false,
                            Some(
                                price(order_type, "stop_price")?
                                    .ok_or_else(|| bad("OCO は stop_price が要ります"))?,
                            ),
                            "ORDERED",
                        ),
                    ],
                    _ => return Err(bad("決済は MARKET・LIMIT・STOP・OCO")),
                };
                if closes.is_empty() {
                    // 建玉を指定しない決済は、反対の向きの古い建玉から減らす。
                    let mut left = q;
                    for p in book
                        .positions
                        .values()
                        .filter(|p| p.pair == pair && p.side != side)
                    {
                        if left == 0 {
                            break;
                        }
                        let take = left.min(p.quantity);
                        closes.push((p.id, take));
                        left -= take;
                    }
                }
                for l in &mut legs {
                    l.closes = closes.clone();
                }
                (legs, q)
            }
            _ => {
                return Err(Fail::new(
                    "INVALID_PARAMS",
                    "position_effect は OPEN か CLOSE(このプロバイダは新規と決済を区別します)",
                ));
            }
        };
        let order = Order {
            client_id: client_id.to_owned(),
            pair,
            quantity,
            request: params.clone(),
            legs,
            fills: Vec::new(),
            reason: None,
            received_ms: received,
            answered_ms: fill_at,
            updated_ms: received,
        };
        book.orders.insert(client_id.to_owned(), order);
        // 成行と、置いた時点で届いている指値・逆指値は、ここで約定させる。
        match_book(&mut book, &self.shape, fill_at, Some(client_id));
        Ok(record(&book.orders[client_id]))
    }

    /// 刻みごとに、置いてある注文を時刻 `now` のレートで見る。約定した数を返す。
    pub fn tick(&self, now: i64) -> usize {
        match_book(&mut lock(&self.book), &self.shape, now, None)
    }
}

fn jst_day(at: &Value) -> Option<String> {
    let ms = ms_of(at.as_str()?)?;
    let text = qrp_provider::time::format_rfc3339_utc(ms.div_euclid(1_000) + 9 * 3_600);
    Some(text[..10].to_string())
}

/// 置いてある脚を見て、届いたものを約定させる。`only` があればその注文だけ。
fn match_book(book: &mut Book, shape: &Shape, now: i64, only: Option<&str>) -> usize {
    let ids: Vec<String> = match only {
        Some(id) => vec![id.to_owned()],
        None => book
            .orders
            .iter()
            .filter(|(_, o)| o.legs.iter().any(|l| l.status == "ORDERED"))
            .map(|(id, _)| id.clone())
            .collect(),
    };
    let mut filled = 0;
    for id in ids {
        let Some(mut order) = book.orders.remove(&id) else {
            continue;
        };
        let (bid, ask) = rate(shape, order.pair, now);
        let mut i = 0;
        while i < order.legs.len() {
            let leg = order.legs[i].clone();
            if leg.status != "ORDERED" {
                i += 1;
                continue;
            }
            let at = match leg.side {
                Side::Buy => ask,
                Side::Sell => bid,
            };
            let price = match (leg.kind, leg.price) {
                (Kind::Market, _) => {
                    let outside = leg.bound.is_some_and(|b| match leg.side {
                        Side::Buy => at > b,
                        Side::Sell => at < b,
                    });
                    if outside {
                        order.legs[i].status = "EXPIRED";
                        order.reason = Some("PRICE_BOUND");
                        order.updated_ms = now;
                        i += 1;
                        continue;
                    }
                    Some(at)
                }
                (Kind::Limit, Some(p)) => match leg.side {
                    Side::Buy => (at <= p).then_some(at.min(p)),
                    Side::Sell => (at >= p).then_some(at.max(p)),
                },
                (Kind::Stop, Some(p)) => match leg.side {
                    Side::Buy => (at >= p).then_some(at),
                    Side::Sell => (at <= p).then_some(at),
                },
                _ => None,
            };
            let Some(price) = price else {
                i += 1;
                continue;
            };
            execute(book, &mut order, i, price, now);
            filled += 1;
            // 約定した新規の脚の守る脚を動かし、OCO の残りの脚を消す。
            if order.legs[i].open {
                let position = order.legs[i].closes.first().map(|c| c.0);
                for l in order.legs.iter_mut().filter(|l| l.status == "WAITING") {
                    l.status = "ORDERED";
                    l.closes = position
                        .map(|p| vec![(p, order.quantity)])
                        .unwrap_or_default();
                }
            } else {
                for (j, l) in order.legs.iter_mut().enumerate() {
                    if j != i && !l.open && l.status == "ORDERED" {
                        l.status = "CANCELED";
                    }
                }
            }
            i = 0;
        }
        book.orders.insert(id, order);
    }
    filled
}

/// 脚 `i` を `price` で約定させ、建玉と約定を書く。
fn execute(book: &mut Book, order: &mut Order, i: usize, price: i64, now: i64) {
    let pair = order.pair;
    let leg = order.legs[i].clone();
    let fill_id = book.next_id;
    book.next_id += 1;
    let mut rows = Vec::new();
    if leg.open {
        let id = book.next_id;
        book.next_id += 1;
        book.positions.insert(
            id,
            Position {
                id,
                pair,
                side: leg.side,
                quantity: order.quantity,
                price,
                opened_ms: now,
            },
        );
        order.legs[i].closes = vec![(id, order.quantity)];
        rows.push((id, order.quantity, None));
    } else {
        for (id, want) in &leg.closes {
            let Some(p) = book.positions.get_mut(id) else {
                continue;
            };
            let take = (*want).min(p.quantity);
            if take == 0 {
                continue;
            }
            let sign = if p.side == Side::Buy { 1.0 } else { -1.0 };
            let pnl = sign * (price - p.price) as f64 * step_value(pair) * take as f64;
            book.realized += pnl;
            p.quantity -= take;
            if p.quantity == 0 {
                book.positions.remove(id);
            }
            rows.push((*id, take, Some(pnl)));
        }
    }
    for (position, size, pnl) in rows {
        let fill = json!({
            "fill_id": format!("{fill_id}-{position}"),
            "broker_order_id": leg.id.to_string(),
            "client_id": order.client_id,
            "instrument": {"symbol": PAIRS[pair].0},
            "side": leg.side.name(),
            "quantity": size.to_string(),
            "price": crate::text(pair, price),
            "fee": "0",
            "at": ms_text(now),
            "position_id": position.to_string(),
            "position_effect": if leg.open { "OPEN" } else { "CLOSE" },
            "realized_pnl": pnl.map(|v| format!("{v:.2}")),
        });
        book.fills.push(fill.clone());
        order.fills.push(fill);
    }
    order.legs[i].status = "EXECUTED";
    order.updated_ms = now;
}

/// 注文の記録(provider.md §4.3、gmo-fx と同じ欄)。
fn record(order: &Order) -> Value {
    let main = order
        .legs
        .iter()
        .find(|l| l.status == "EXECUTED")
        .or_else(|| order.legs.first())
        .expect("an order has a leg");
    let main_id = main.id.to_string();
    let filled: u64 = order
        .fills
        .iter()
        .filter(|f| f["broker_order_id"].as_str() == Some(main_id.as_str()))
        .filter_map(|f| f["quantity"].as_str()?.parse::<u64>().ok())
        .sum();
    let filled = if main.status == "EXECUTED" {
        filled.max(order.quantity)
    } else {
        0
    };
    let request = &order.request;
    let mut record = json!({
        "client_id": order.client_id,
        "broker_order_id": order.legs[0].id.to_string(),
        "instrument": {"symbol": PAIRS[order.pair].0},
        "side": request["side"],
        "quantity": order.quantity.to_string(),
        "order_type": request["order_type"],
        "position_effect": request["position_effect"],
        "close": request["close"],
        "protect": request["protect"],
        "state": state_of(main.status, filled, order.quantity),
        "filled_quantity": filled.to_string(),
        "updated_at": ms_text(order.updated_ms),
        "x-broker_status": main.status,
        "x-broker_ordered_at": ms_text(order.received_ms),
        "x-timing": {"received_at": ms_text(order.received_ms), "sent_at": ms_text(order.received_ms),
            "answered_at": ms_text(order.answered_ms), "round_trip_ms": order.answered_ms - order.received_ms,
            "lookup_ms": 0},
    });
    let mine: Vec<&Value> = order
        .fills
        .iter()
        .filter(|f| f["broker_order_id"].as_str() == Some(main_id.as_str()))
        .collect();
    if let Some(last) = mine.last() {
        record["avg_price"] = last["price"].clone();
        record["x-filled_at"] = last["at"].clone();
        record["x-fills"] = json!(mine);
    }
    if let Some(reason) = order.reason {
        record["reason"] = json!(reason);
    }
    if order.legs.len() > 1 {
        record["x-legs"] = json!(
            order
                .legs
                .iter()
                .map(|l| json!({"role": l.role, "broker_order_id": l.id.to_string(), "kind": l.kind.name(),
                    "status": l.status, "price": l.price.map(|p| crate::text(order.pair, p))}))
                .collect::<Vec<_>>()
        );
    }
    record
}
