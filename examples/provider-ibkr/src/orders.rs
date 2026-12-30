//! 発注系: what-if・指値DAYの発注・取消。ペーパー口座だけ(ライブは `--allow-live` が無い限り拒否)。
//!
//! 東証株は、conid・呼値の表・売買単位を実行時に Gateway から引く(固定値を持たない)。
//! 相場データには依存しない(価格は呼び出し側が指定する)。出せるのは、指値(LMT)× 当日(DAY)と、
//! 寄付きの成行(`MARKET × OPEN × DAY`)の2つ。寄付き(OPG)の指定は東証で IBKR が拒否する(error 201)ので、
//! 寄付きの成行は、寄付き前(日本時間 8:00〜8:19)に出す成行・当日(MKT DAY)で表す。
//! ペーパー口座で 08:15 に出した MKT DAY が 09:00:00 の板寄せで約定した(2026-11-25、9432 100株)。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ibapi::client::blocking::Client;
use ibapi::contracts::Contract;
use ibapi::orders::{Action, Order, OrderState, PlaceOrder, TimeInForce};
use ibapi::subscriptions::SubscriptionItem;
use serde_json::{Value, json};

use crate::{Fail, dec, map_err, now_utc, orders_list};

/// 発注・取消で、最初の状態が返るまで待つ時間の上限。
const ACK_TIMEOUT: Duration = Duration::from_secs(10);
const QUERY_TIMEOUT: Duration = Duration::from_secs(15);

/// 東証。経路は SMART(TSEJ への直接ルーティングは IBKR の API 予備設定で拒否される: error 10311)。
const PRIMARY: &str = "TSEJ";
const ROUTE: &str = "SMART";

#[derive(Debug, Clone, PartialEq)]
pub struct Instrument {
    pub contract: Contract,
    /// 売買単位。`size_increment` があればそれ、なければ `min_size`。
    pub lot: f64,
    pub min_size: f64,
    /// (下端の価格, 呼値)。下端の昇順。
    pub ticks: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Debug, Clone)]
pub struct Request {
    pub client_id: String,
    pub account: String,
    pub symbol: String,
    pub side: Side,
    pub quantity: f64,
    /// 指値。`None` は寄付きの成行(寄付き前に出す MKT DAY)。
    pub limit_price: Option<f64>,
}

/// 寄付きの成行を受け付ける時間(日本時間、分)。8:00〜8:19(0.6.3)。
/// 8:20 には JapanNext PTS の昼の取引が始まり(松井証券の案内。SBI の案内は 9:00 で食い違う)、
/// SMART の成行が東証の板寄せより先に PTS で約定しうるので、8:20 以降は出さない(spec の cutoffs.MARKET_OPEN)。
pub const OPEN_WINDOW_START_MIN: u32 = 8 * 60;
pub const OPEN_WINDOW_END_MIN: u32 = 8 * 60 + 20;

/// 寄付きの成行を、いま出してよいか。`tokyo_min` は日本時間の 0:00 からの分、`weekday` は月=1〜日=7。
/// 祝日は見ない(取引所が受け付けない日は IBKR が次の取引日まで持つか拒否する。QRP が判断日で止める)。
pub fn check_open_window(tokyo_min: u32, weekday: u8) -> Result<(), Fail> {
    if weekday >= 6 {
        return Err(Fail::new(
            "CUTOFF",
            "寄付きの成行は平日の 8:00〜8:19(日本時間)にだけ出せます(土日)",
        ));
    }
    if !(OPEN_WINDOW_START_MIN..OPEN_WINDOW_END_MIN).contains(&tokyo_min) {
        return Err(Fail::new(
            "CUTOFF",
            "寄付きの成行は 8:00〜8:19(日本時間)にだけ出せます。過ぎた分は出しません",
        ));
    }
    Ok(())
}

/// 呼値に合う価格(買いは切り下げ、売りは切り上げた値)。発注には使わない: 合わない価格は `require_tick` が断る。断りの文に最も近い価格を書くための計算。
pub fn round_to_tick(ticks: &[(f64, f64)], price: f64, side: Side) -> Option<f64> {
    let inc = ticks
        .iter()
        .rev()
        .find(|(low, _)| price >= *low)
        .map(|(_, inc)| *inc)?;
    if inc <= 0.0 {
        return None;
    }
    let n = price / inc;
    let nearest = n.round();
    let steps = if (n - nearest).abs() < 1e-6 {
        nearest
    } else if side == Side::Buy {
        n.floor()
    } else {
        n.ceil()
    };
    // 10進の小数が出ないよう、呼値の桁で丸め直す。
    let value = steps * inc;
    Some((value * 1e8).round() / 1e8)
}

/// 指値が呼値に合っているかの検査。合っていなければ**動かさずに断る**(利用者の入れた値を丸めて出さない)。
/// 断りの文には、最も近い呼値の価格(買いなら下、売りなら上)を、参考として書く。
pub fn require_tick(ticks: &[(f64, f64)], price: f64) -> Result<f64, Fail> {
    let (down, up) = (
        round_to_tick(ticks, price, Side::Buy),
        round_to_tick(ticks, price, Side::Sell),
    );
    match (down, up) {
        (Some(d), Some(u)) if (d - price).abs() <= 1e-9 && (u - price).abs() <= 1e-9 => Ok(price),
        (Some(d), Some(u)) => Err(Fail::new(
            "ORDER_NOT_ALLOWED",
            format!(
                "limit_price {} は呼値に合いません。値を動かさずに断ります(最も近い呼値の価格: 下 {} ・上 {})",
                dec(price).unwrap_or_default(),
                dec(d).unwrap_or_default(),
                dec(u).unwrap_or_default()
            ),
        )),
        _ => Err(Fail::new(
            "ORDER_NOT_ALLOWED",
            "呼値の表で価格を決められません",
        )),
    }
}

/// 同じ `client_id` の記録が、今の依頼と同じ中身か(銘柄・売買・数量・指値)。違えば断る。
/// 二重送信を防ぐために前の記録を返す道は、中身が同じ時だけ使う。違う中身の依頼に前の記録を返すと、
/// 呼んだ側には新しい値で出たように見える。
pub fn same_as_asked(record: &Value, req: &Request, price: Option<f64>) -> Result<(), Fail> {
    let mut differs: Vec<&str> = Vec::new();
    if record["instrument"]["symbol"]
        .as_str()
        .is_some_and(|s| !s.eq_ignore_ascii_case(&req.symbol))
    {
        differs.push("銘柄");
    }
    let side = if req.side == Side::Buy { "BUY" } else { "SELL" };
    if record["side"].as_str().is_some_and(|s| s != side) {
        differs.push("売買");
    }
    let number = |v: &Value| v.as_str().and_then(|t| t.parse::<f64>().ok());
    if number(&record["quantity"]).is_some_and(|q| (q - req.quantity).abs() > 1e-9) {
        differs.push("数量");
    }
    if record["order_type"].is_object() {
        let recorded = number(&record["order_type"]["x-limit_price"]).filter(|p| *p > 0.0);
        let same = match (recorded, price) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() <= 1e-9,
            _ => false,
        };
        if !same {
            differs.push("指値");
        }
    }
    if differs.is_empty() {
        return Ok(());
    }
    Err(Fail::new(
        "ORDER_NOT_ALLOWED",
        format!(
            "この client_id の注文は、別の中身(違うのは{})で既にあります。新しく出さず、前の記録も返しません。値を変えるなら別の client_id で",
            differs.join("・")
        ),
    ))
}

/// 売買単位の検査。単位が取れていなければ拒否する(0や100で埋めない)。
pub fn check_quantity(inst: &Instrument, quantity: f64) -> Result<(), Fail> {
    if quantity <= 0.0 || quantity.fract() != 0.0 {
        return Err(Fail::new("ORDER_NOT_ALLOWED", "quantity は正の整数"));
    }
    if quantity < inst.min_size || (quantity / inst.lot).fract().abs() > 1e-9 {
        return Err(Fail::new(
            "ORDER_NOT_ALLOWED",
            format!(
                "quantity は最小{}・{}の倍数(この銘柄の売買単位)",
                dec(inst.min_size).unwrap_or_default(),
                dec(inst.lot).unwrap_or_default()
            ),
        ));
    }
    Ok(())
}

pub fn parse_request(params: &Value, account: String, need_id: bool) -> Result<Request, Fail> {
    let client_id = match params["client_id"].as_str() {
        Some(c) if !c.is_empty() && c.len() <= 64 && c.chars().all(|ch| ch.is_ascii_graphic()) => {
            c.to_string()
        }
        None if !need_id => "whatif".to_string(),
        _ => {
            return Err(Fail::new(
                "INVALID_PARAMS",
                "client_id は印字できるASCII 1〜64字",
            ));
        }
    };
    let ins = &params["instrument"];
    if ins["market"].as_str() != Some("JP") {
        return Err(Fail::new("ORDER_NOT_ALLOWED", "market は JP だけです"));
    }
    let symbol = ins["symbol"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 8 && s.chars().all(|c| c.is_ascii_alphanumeric()))
        .ok_or_else(|| Fail::new("INVALID_PARAMS", "symbol は英数字8字まで"))?
        .to_string();
    let side = match params["side"].as_str() {
        Some("BUY") => Side::Buy,
        Some("SELL") => Side::Sell,
        _ => return Err(Fail::new("INVALID_PARAMS", "side は BUY か SELL")),
    };
    let quantity = decimal(&params["quantity"], "quantity")?;
    let ot = &params["order_type"];
    let shape = (
        ot["kind"].as_str(),
        ot["session"].as_str(),
        ot["valid"].as_str(),
    );
    let limit_price = match shape {
        (Some("LIMIT"), Some("REGULAR"), Some("DAY")) => {
            let p = decimal(&ot["limit_price"], "limit_price")?;
            if p <= 0.0 {
                return Err(Fail::new("INVALID_PARAMS", "limit_price は正の数"));
            }
            Some(p)
        }
        (Some("MARKET"), Some("OPEN"), Some("DAY")) => {
            if !ot["limit_price"].is_null() {
                return Err(Fail::new(
                    "INVALID_PARAMS",
                    "寄付きの成行に limit_price は付けません",
                ));
            }
            None
        }
        _ => {
            return Err(Fail::new(
                "ORDER_NOT_ALLOWED",
                "出せるのは LIMIT × REGULAR × DAY(指値・当日)と MARKET × OPEN × DAY(寄付きの成行)だけです",
            ));
        }
    };
    Ok(Request {
        client_id,
        account,
        symbol,
        side,
        quantity,
        limit_price,
    })
}

/// 10進の文字列だけを受ける(JSONの数・指数表記は拒否。仕様 §2.2)。
fn decimal(v: &Value, name: &str) -> Result<f64, Fail> {
    let bad = || {
        Fail::new(
            "INVALID_PARAMS",
            format!("{name} は10進の文字列(指数表記なし)"),
        )
    };
    let s = v.as_str().ok_or_else(bad)?;
    let ok = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_digit() || c == '.')
        && s.matches('.').count() <= 1;
    match s.parse::<f64>() {
        Ok(x) if ok && x.is_finite() => Ok(x),
        _ => Err(bad()),
    }
}

/// 銘柄コードから契約・売買単位・呼値の表を引く。購読は要らない。
pub fn resolve(
    client: &Client,
    cache: &std::sync::Mutex<HashMap<String, Instrument>>,
    symbol: &str,
) -> Result<Instrument, Fail> {
    if let Some(i) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(symbol) {
        return Ok(i.clone());
    }
    let probe = Contract::stock(symbol)
        .on_exchange(PRIMARY)
        .in_currency("JPY")
        .build();
    let sub = client
        .contract_details_stream(&probe)
        .subscribe()
        .map_err(map_err)?;
    let details = sub
        .collect_to_end_within(QUERY_TIMEOUT)
        .map_err(|e| match &e {
            ibapi::Error::Notice(n) if n.code == 200 => Fail::new(
                "ORDER_NOT_ALLOWED",
                format!("IBKR に東証の銘柄がありません: {symbol}"),
            ),
            _ => map_err(e),
        })?;
    let mut found = details.into_iter().filter(|d| d.contract.contract_id != 0);
    let d = found.next().ok_or_else(|| {
        Fail::new(
            "ORDER_NOT_ALLOWED",
            format!("IBKR に東証の銘柄がありません: {symbol}"),
        )
    })?;
    if found.next().is_some() {
        return Err(Fail::new(
            "ORDER_NOT_ALLOWED",
            format!("銘柄が一意に決まりません: {symbol}"),
        ));
    }
    let min_size = d.min_size;
    let lot = d
        .size_increment
        .or(d.min_size)
        .filter(|x| *x > 0.0)
        .ok_or_else(|| {
            Fail::new(
                "ORDER_NOT_ALLOWED",
                "IBKR が売買単位(minSize/sizeIncrement)を返さないので出せません",
            )
        })?;
    let rule_index = d
        .valid_exchanges
        .iter()
        .position(|e| e == PRIMARY)
        .unwrap_or(0);
    let rule_id: i32 = d
        .market_rule_ids
        .get(rule_index)
        .or_else(|| d.market_rule_ids.first())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            Fail::new(
                "ORDER_NOT_ALLOWED",
                "IBKR が呼値の規則を返さないので出せません",
            )
        })?;
    let rule = client.market_rule(rule_id).map_err(map_err)?;
    let mut ticks: Vec<(f64, f64)> = rule
        .price_increments
        .iter()
        .map(|p| (p.low_edge, p.increment))
        .collect();
    ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
    if ticks.is_empty() {
        return Err(Fail::new("ORDER_NOT_ALLOWED", "呼値の表が空です"));
    }
    // 注文の契約: conid を固定し、経路は SMART、主市場は TSEJ。
    let mut contract = Contract::stock(symbol)
        .on_exchange(ROUTE)
        .primary(PRIMARY)
        .in_currency("JPY")
        .build();
    contract.contract_id = d.contract.contract_id;
    let inst = Instrument {
        contract,
        lot,
        min_size: min_size.unwrap_or(lot),
        ticks,
    };
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(symbol.to_string(), inst.clone());
    Ok(inst)
}

fn build_order(req: &Request, price: Option<f64>, order_id: i32, what_if: bool) -> Order {
    Order {
        order_id,
        action: match req.side {
            Side::Buy => Action::Buy,
            Side::Sell => Action::Sell,
        },
        total_quantity: req.quantity,
        // 寄付きの成行は MKT DAY(OPG は東証で拒否される)。outsideRth は既定の false。
        order_type: if price.is_some() { "LMT" } else { "MKT" }.to_string(),
        limit_price: price,
        tif: TimeInForce::Day,
        order_ref: req.client_id.clone(),
        account: req.account.clone(),
        transmit: true,
        what_if,
        ..Order::default()
    }
}

/// 拒否ではなく通知として届くもの(399: 注文メッセージ。例: 次の取引日まで取引所に出ない)。
fn is_soft(code: i32) -> bool {
    code == ibapi::ORDER_MESSAGE_CODE || ibapi::WARNING_CODE_RANGE.contains(&code)
}

/// Gateway と IBKR のあいだが切れた知らせ(1100・1300・2110)。注文の断りではない。
fn is_connectivity(code: i32) -> bool {
    matches!(code, 1100 | 1300 | 2110)
}

/// 321 で、文面に「Read-Only」とある物: Gateway 自身が「読み取り専用APIなので受けない」と答えている。
/// 注文は受け付けられておらず、人が Gateway の設定を直せば済むので、断り(`READ_ONLY_GATEWAY`)として返す。
/// 文面のない 321 は、番号表に説明がなく、断りと言い切れないので含めない。
fn gateway_read_only(n: &ibapi::Notice) -> bool {
    n.code == 321 && n.message.contains("Read-Only")
}

/// 渡した操作の種類。同じ番号でも、流れで意味が変わるものがある(202)。
#[derive(Clone, Copy, PartialEq, Debug)]
enum Flow {
    Place,
    Cancel,
}

/// 注文・取消を Gateway へ渡した**後**に届いた誤りが、「会社が断った」と言い切れる物か。
///
/// 言い切るのは、IB の公式の番号表(<https://interactivebrokers.github.io/tws-api/message_codes.html>)で、
/// その操作が断られた・通らなかったとはっきり書いてある番号だけ:
/// - 発注: 201「Order rejected - Reason:」(IB のサーバーが注文を断った)。
/// - 取消: 135「Can't find order with ID =」(今ない注文の取消)、161「Cancel attempted when order is not
///   in a cancellable state」(取り消せない状態)。
/// - 発注・取消とも: 321 で文面に「Read-Only」とある物(`gateway_read_only`。Gateway 自身の答え)。
///
/// それ以外は、番号が表にあっても、知らなくても、断りにしない。399(注文の通知。警告のこともある)、
/// 21xx(警告)、文面のない 321、接続の知らせ(1100・1300・2110)、読めない・切れた誤りは、渡した注文が
/// 受け付けられたかもしれないので、一覧で確かめる(結果不明)。
///
/// 202「Order cancelled - Reason:」は、取消の流れでは取消の確認(成功。`cancel` が先に拾う)、
/// 発注の流れでは「出した注文が IB のサーバーで取り消された」知らせで、断りではない
/// (注文は一度受け付けられたかもしれない)ので、どちらでもここでは断りにしない。
fn refused_by_broker(error: &ibapi::Error, flow: Flow) -> bool {
    match (error, flow) {
        (ibapi::Error::Notice(n), Flow::Place) => n.code == 201 || gateway_read_only(n),
        (ibapi::Error::Notice(n), Flow::Cancel) => {
            matches!(n.code, 135 | 161) || gateway_read_only(n)
        }
        _ => false,
    }
}

/// 注文に結びついたエラー。Gateway が読み取り専用API(321)なら、人の操作を求める。
fn order_err(error: ibapi::Error) -> Fail {
    match &error {
        ibapi::Error::Notice(n) if n.code == 321 || n.message.contains("Read-Only") => Fail::new(
            "READ_ONLY_GATEWAY",
            format!(
                "Gateway の「読み取り専用API」がオンで注文を受け付けません(IB {}: {})",
                n.code, n.message
            ),
        ),
        ibapi::Error::Notice(n) => {
            let mut f = Fail::new("BROKER_REJECTED", format!("IB {}: {}", n.code, n.message));
            f.detail = Some(json!({"ib_code": n.code}));
            f
        }
        _ => map_err(error),
    }
}

/// 拡張 `x-ibkr.orders.whatif`: 発注せずに、手数料と証拠金への影響を IBKR に計算させる。
pub fn dry_run(
    client: &Client,
    inst: &Instrument,
    req: &Request,
    price: Option<f64>,
) -> Result<Value, Fail> {
    let order_id = client.next_order_id();
    let order = build_order(req, price, order_id, true);
    let sub = client
        .place_order(order_id, &inst.contract, &order)
        .map_err(map_err)?;
    let deadline = Instant::now() + ACK_TIMEOUT;
    loop {
        match sub.next_timeout(deadline.saturating_duration_since(Instant::now())) {
            Some(Ok(SubscriptionItem::Data(PlaceOrder::OpenOrder(od)))) => {
                return Ok(what_if_json(&od.order_state, price));
            }
            Some(Ok(_)) => {}
            Some(Err(ibapi::Error::Notice(n))) if is_soft(n.code) => {}
            Some(Err(e)) => return Err(order_err(e)),
            None => return Err(Fail::new("TIMEOUT", "what-if の応答がありません")),
        }
    }
}

fn what_if_json(s: &OrderState, price: Option<f64>) -> Value {
    let f = |v: Option<f64>| v.and_then(dec).map_or(Value::Null, Value::from);
    json!({
        "price": price.and_then(dec),
        "commission": {"amount": f(s.commission), "currency": s.commission_currency,
                       "min": f(s.minimum_commission), "max": f(s.maximum_commission)},
        "margin": {"currency": s.margin_currency,
            "initial": {"before": f(s.initial_margin_before), "change": f(s.initial_margin_change), "after": f(s.initial_margin_after)},
            "maintenance": {"before": f(s.maintenance_margin_before), "change": f(s.maintenance_margin_change), "after": f(s.maintenance_margin_after)},
            "equity_with_loan": {"before": f(s.equity_with_loan_before), "change": f(s.equity_with_loan_change), "after": f(s.equity_with_loan_after)}},
        "as_of": now_utc(),
    })
}

/// 発注。同じ `client_id` が既にあれば出さずにその記録を返す(冪等。確かめられなければ出さない)。
pub fn place(
    client: &Client,
    inst: &Instrument,
    req: &Request,
    price: Option<f64>,
    max_open: usize,
) -> Result<Value, Fail> {
    if let Some(existing) = find_by_client_id(client, &req.client_id)? {
        same_as_asked(&existing, req, price)?;
        return Ok(existing);
    }
    // 同時に出せる未約定の注文の数(spec の limits.open_orders)。
    let open = count_open(&orders_list(client, None)?);
    if open >= max_open {
        return Err(Fail::new(
            "ORDER_NOT_ALLOWED",
            format!("未約定の注文が{open}件あり、同時に出せる上限({max_open}件)です"),
        ));
    }
    let order_id = client.next_order_id();
    let order = build_order(req, price, order_id, false);
    let sub = client
        .place_order(order_id, &inst.contract, &order)
        .map_err(map_err)?;
    // ここから先は IBKR へ渡した後。接続が切れても CONNECT(出していない)とは言わず、
    // 一覧で確かめて、確かめられなければ UNKNOWN の記録を返す(仕様 §5.3、QRP は再送しない)。
    let deadline = Instant::now() + ACK_TIMEOUT;
    let mut notices: Vec<String> = Vec::new();
    let mut acked = false;
    let mut lost = false;
    loop {
        match sub.next_timeout(deadline.saturating_duration_since(Instant::now())) {
            Some(Ok(SubscriptionItem::Data(
                PlaceOrder::OrderStatus(_) | PlaceOrder::OpenOrder(_),
            ))) => {
                acked = true;
                break;
            }
            Some(Ok(SubscriptionItem::Notice(n))) => {
                notices.push(format!("IB {}: {}", n.code, n.message))
            }
            Some(Ok(_)) => {}
            Some(Err(ibapi::Error::Notice(n))) if is_soft(n.code) => {
                notices.push(format!("IB {}: {}", n.code, n.message))
            }
            Some(Err(e)) if refused_by_broker(&e, Flow::Place) => return Err(order_err(e)),
            // 断りと言い切れない通知(知らない番号・321 など): 断りにせず、通知を記録に残して一覧で確かめる。
            Some(Err(ibapi::Error::Notice(n))) if !is_connectivity(n.code) => {
                notices.push(format!("IB {}: {}", n.code, n.message));
                break;
            }
            // 接続が切れた・読めない誤り・接続の知らせ。
            Some(Err(_)) => {
                lost = true;
                break;
            }
            None => break,
        }
    }
    // 正は問い合わせ: 受付の応答ではなく、一覧に載った記録を返す。
    let mut record = match find_by_client_id(client, &req.client_id) {
        Ok(Some(r)) => r,
        _ => json!({
            "client_id": req.client_id, "state": "UNKNOWN", "updated_at": now_utc(),
            "x-filled_quantity_unknown": true,
            "reason": "発注の結果が分かりません。orders.list で確かめてください(再送しない)",
        }),
    };
    if lost {
        record["x-connection_lost_after_handoff"] = json!(true);
    }
    if !acked && record["state"] != "UNKNOWN" && record["state"] == "PENDING" {
        record["x-ack"] = json!("timeout");
    }
    if !notices.is_empty() {
        record["x-notices"] = json!(notices);
    }
    Ok(record)
}

/// 一覧のうち、まだ約定も取消もしていない注文の数。
pub fn count_open(listed: &Value) -> usize {
    listed["orders"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|o| matches!(o["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED")))
                .count()
        })
        .unwrap_or(0)
}

/// `client_id`(= IBKR の orderRef)で当日の注文を探す(未完了と完了の両方)。
pub fn find_by_client_id(client: &Client, client_id: &str) -> Result<Option<Value>, Fail> {
    let listed = orders_list(client, Some(client_id))?;
    Ok(listed["orders"].as_array().and_then(|a| a.first()).cloned())
}

/// 取消。取り消せるのは、この接続(clientId)が出した未完了の注文。
pub fn cancel(client: &Client, client_id: &str) -> Result<Value, Fail> {
    let open = client.all_open_orders().map_err(map_err)?;
    let rows = open.collect_to_end_within(QUERY_TIMEOUT).map_err(map_err)?;
    let target = rows.into_iter().find_map(|o| match o {
        ibapi::orders::Orders::OrderData(d) if d.order.order_ref == client_id => Some(d.order_id),
        _ => None,
    });
    let Some(order_id) = target else {
        return Err(Fail::new(
            "CANCEL_NOT_ALLOWED",
            "取り消せる未完了の注文がありません(約定済み・取消済み・存在しない)",
        ));
    };
    let sub = client.cancel_order(order_id, "").map_err(map_err)?;
    let deadline = Instant::now() + ACK_TIMEOUT;
    loop {
        match sub.next_timeout(deadline.saturating_duration_since(Instant::now())) {
            Some(Ok(SubscriptionItem::Data(ibapi::orders::CancelOrder::OrderStatus(s)))) => {
                use ibapi::orders::OrderStatusKind as K;
                match s.status {
                    K::Cancelled | K::ApiCancelled => break,
                    K::Filled => {
                        return Err(Fail::new("CANCEL_NOT_ALLOWED", "約定済みで取り消せません"));
                    }
                    _ => {}
                }
            }
            // 取消の確認は、状態 Cancelled か、通知 202(Order Canceled)で届く。
            Some(Ok(SubscriptionItem::Notice(n))) if n.code == ibapi::ORDER_CANCELLED_CODE => break,
            Some(Err(ibapi::Error::Notice(n))) if n.code == ibapi::ORDER_CANCELLED_CODE => break,
            Some(Ok(_)) => {}
            Some(Err(ibapi::Error::Notice(n))) if is_soft(n.code) => {}
            // 取消が通らなかったと、番号表にはっきり書いてある通知(135・161)だけを断りにする。
            Some(Err(e)) if refused_by_broker(&e, Flow::Cancel) => return Err(order_err(e)),
            // 応答が来ない、または渡した後のそのほかの誤り(接続切れ・読めない・知らない番号): 正は問い合わせ。
            // 一覧で取消済みなら成功、そうでなければ時間切れ。
            Some(Err(_)) | None => {
                return match find_by_client_id(client, client_id) {
                    Ok(Some(r)) if r["state"] == "CANCELLED" => Ok(r),
                    _ => Err(Fail::new(
                        "TIMEOUT",
                        "取消の確認がありません。orders.list で確かめてください",
                    )),
                };
            }
        }
    }
    Ok(cancelled_record(
        client_id,
        find_by_client_id(client, client_id),
        &now_utc(),
    ))
}

/// 取消の確認(状態 Cancelled か通知 202)が届いた**後**の、記録。確認は届いているので、読み直しの失敗や
/// 一覧に無いことを、エラー(「取り消していない」と読まれる)にしない。読み直せなかった時は、取消済みの
/// 最小の記録に、読めなかった理由の印(`x-read_failed`)を付けて返す。
fn cancelled_record(client_id: &str, found: Result<Option<Value>, Fail>, at: &str) -> Value {
    match found {
        Ok(Some(r)) => r,
        // 確認だけの最小の記録: 約定の数量は読んでいないので、0 と書かず、欄なし+印にする。
        Ok(None) => json!({
            "client_id": client_id, "state": "CANCELLED", "updated_at": at,
            "x-filled_quantity_unknown": true,
        }),
        Err(e) => json!({
            "client_id": client_id, "state": "CANCELLED", "updated_at": at,
            "x-filled_quantity_unknown": true,
            "x-read_failed": {"code": e.code, "message": e.message},
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 東証の呼値の「形」だけを使う合成の表(実データではない)。
    fn ticks() -> Vec<(f64, f64)> {
        vec![(0.0, 1.0), (3000.0, 5.0), (30000.0, 10.0)]
    }

    #[test]
    fn prices_round_to_the_less_aggressive_side() {
        let t = ticks();
        assert_eq!(round_to_tick(&t, 1000.0, Side::Buy), Some(1000.0));
        assert_eq!(round_to_tick(&t, 3002.0, Side::Buy), Some(3000.0));
        assert_eq!(round_to_tick(&t, 3002.0, Side::Sell), Some(3005.0));
        assert_eq!(round_to_tick(&t, 2999.5, Side::Buy), Some(2999.0));
        assert_eq!(round_to_tick(&t, 30001.0, Side::Sell), Some(30010.0));
        assert_eq!(round_to_tick(&t, -1.0, Side::Buy), None);
        assert_eq!(round_to_tick(&[], 10.0, Side::Buy), None);
    }

    #[test]
    fn a_confirmed_cancel_is_never_turned_into_an_error_by_a_failed_reread() {
        let at = "2026-12-30T00:00:00Z";
        let r = cancelled_record("c1", Err(Fail::new("CONNECT", "切れた")), at);
        assert_eq!(r["state"], "CANCELLED");
        assert_eq!(r["x-read_failed"]["code"], "CONNECT");
        let r = cancelled_record("c1", Ok(None), at);
        assert_eq!(r["state"], "CANCELLED");
        assert!(r["x-read_failed"].is_null());
        // 最小の記録に約定の数量の欄は無い(0 と書かない)。
        assert!(r.get("filled_quantity").is_none());
        assert_eq!(r["x-filled_quantity_unknown"], true);
        let listed = json!({"client_id": "c1", "state": "CANCELLED", "broker_order_id": "7"});
        assert_eq!(cancelled_record("c1", Ok(Some(listed.clone())), at), listed);
    }

    #[test]
    fn after_handing_over_only_what_the_code_table_calls_a_refusal_is_a_refusal() {
        fn notice_with(code: i32, message: &str) -> ibapi::Error {
            ibapi::Error::Notice(ibapi::Notice {
                request_id: None,
                code,
                message: message.into(),
                error_time: None,
                advanced_order_reject_json: String::new(),
            })
        }
        fn notice(code: i32) -> ibapi::Error {
            notice_with(code, "x")
        }
        // 321 は、文面に Read-Only がある時だけ断り(READ_ONLY_GATEWAY)。文面のない 321 は結果不明。
        let ro = notice_with(
            321,
            "Error validating request:-'bP' : cause - Read-Only API is enabled",
        );
        for flow in [Flow::Place, Flow::Cancel] {
            assert!(refused_by_broker(&ro, flow), "read-only {flow:?}");
            assert!(
                !refused_by_broker(&notice(321), flow),
                "321 without text {flow:?}"
            );
            // Read-Only の文面でも、321 以外の番号は断りにしない。
            assert!(!refused_by_broker(&notice_with(399, "Read-Only"), flow));
        }
        assert_eq!(order_err(ro).code, "READ_ONLY_GATEWAY");
        // 発注: 201「Order rejected」だけが断り。
        assert!(refused_by_broker(&notice(201), Flow::Place));
        // 399(注文の通知。警告のこともある)・202(出した注文が取り消された知らせ)・知らない番号・
        // 21xx の警告・接続の知らせは、断りにしない。
        for code in [
            399, 202, 2100, 2102, 2109, 2137, 1100, 1300, 2110, 9999, 0, 103, 110, 160,
        ] {
            assert!(
                !refused_by_broker(&notice(code), Flow::Place),
                "place {code}"
            );
        }
        // 取消: 135・161(取消が通らなかった)だけが断り。202 は取消の確認で、断りではない。
        for code in [135, 161] {
            assert!(
                refused_by_broker(&notice(code), Flow::Cancel),
                "cancel {code}"
            );
        }
        for code in [201, 202, 399, 2100, 1100, 9999] {
            assert!(
                !refused_by_broker(&notice(code), Flow::Cancel),
                "cancel {code}"
            );
        }
        // 発注で 135・161 は断りにしない(取消の番号)。
        for code in [135, 161] {
            assert!(
                !refused_by_broker(&notice(code), Flow::Place),
                "place {code}"
            );
        }
        // 接続が切れた・読めない・そのほかの誤りは、どちらの流れでも断りにしない。
        for flow in [Flow::Place, Flow::Cancel] {
            assert!(!refused_by_broker(&ibapi::Error::ConnectionReset, flow));
            assert!(!refused_by_broker(
                &ibapi::Error::Io(std::io::Error::from(std::io::ErrorKind::BrokenPipe)),
                flow
            ));
            assert!(!refused_by_broker(&ibapi::Error::Simple("x".into()), flow));
            assert!(!refused_by_broker(&ibapi::Error::ConnectionFailed, flow));
        }
    }
    #[test]
    fn the_same_client_id_with_other_content_is_refused_and_the_same_content_is_not() {
        let req = Request {
            client_id: "c1".into(),
            account: "DU1".into(),
            symbol: "7203".into(),
            side: Side::Buy,
            quantity: 100.0,
            limit_price: Some(3000.0),
        };
        let record = json!({"client_id": "c1", "instrument": {"symbol": "7203"}, "side": "BUY",
            "quantity": "100", "order_type": {"kind": "LIMIT", "x-limit_price": "3000"}});
        assert!(same_as_asked(&record, &req, Some(3000.0)).is_ok());
        let mut r = record.clone();
        r["quantity"] = json!("100.0");
        assert!(same_as_asked(&r, &req, Some(3000.0)).is_ok());
        for (field, value, word) in [
            ("quantity", json!("200"), "数量"),
            ("side", json!("SELL"), "売買"),
        ] {
            let mut r = record.clone();
            r[field] = value;
            let e = same_as_asked(&r, &req, Some(3000.0)).unwrap_err();
            assert_eq!(e.code, "ORDER_NOT_ALLOWED");
            assert!(e.message.contains(word), "{}", e.message);
        }
        let mut r = record.clone();
        r["instrument"]["symbol"] = json!("6758");
        assert!(same_as_asked(&r, &req, Some(3000.0)).is_err());
        assert!(same_as_asked(&record, &req, Some(3005.0)).is_err());
        assert!(same_as_asked(&record, &req, None).is_err());
    }

    #[test]
    fn a_price_off_the_tick_is_refused_not_moved() {
        let t = [(0.0, 1.0), (3000.0, 5.0), (30000.0, 10.0)];
        // On the tick: the very value asked for comes back.
        assert_eq!(require_tick(&t, 1000.0).ok(), Some(1000.0));
        assert_eq!(require_tick(&t, 3005.0).ok(), Some(3005.0));
        // Off the tick: refused, with the nearest ticks in the message, whichever the side.
        let e = require_tick(&t, 3002.0).unwrap_err();
        assert_eq!(e.code, "ORDER_NOT_ALLOWED");
        assert!(
            e.message.contains("3002") && e.message.contains("3000") && e.message.contains("3005"),
            "{}",
            e.message
        );
        assert!(require_tick(&t, 2999.5).is_err());
        // A hair off (more than float noise) is off too: nothing is nudged.
        assert!(require_tick(&t, 1000.0000001).is_err());
        // No table: refused.
        assert!(require_tick(&[], 10.0).is_err());
    }

    fn inst(lot: f64, min: f64) -> Instrument {
        Instrument {
            contract: Contract::default(),
            lot,
            min_size: min,
            ticks: ticks(),
        }
    }

    #[test]
    fn quantity_follows_the_instrument_lot() {
        assert!(check_quantity(&inst(100.0, 100.0), 300.0).is_ok());
        assert!(check_quantity(&inst(100.0, 100.0), 150.0).is_err());
        assert!(check_quantity(&inst(100.0, 100.0), 0.0).is_err());
        assert!(
            check_quantity(&inst(10.0, 10.0), 30.0).is_ok(),
            "ETFは10株単位"
        );
        assert!(check_quantity(&inst(10.0, 10.0), 5.0).is_err());
    }

    fn params() -> Value {
        json!({"client_id": "c-1", "instrument": {"market": "JP", "symbol": "7203"}, "side": "BUY",
               "quantity": "100",
               "order_type": {"kind": "LIMIT", "session": "REGULAR", "valid": "DAY", "limit_price": "1000"}})
    }

    #[test]
    fn request_parsing_is_strict() {
        let r = parse_request(&params(), "DUX".into(), true).unwrap();
        assert_eq!(
            (r.side, r.quantity, r.limit_price),
            (Side::Buy, 100.0, Some(1000.0))
        );
        let mut p = params();
        p["order_type"]["session"] = json!("OPEN");
        assert_eq!(
            parse_request(&p, "DUX".into(), true).unwrap_err().code,
            "ORDER_NOT_ALLOWED",
            "指値の寄付き(寄指)は出さない"
        );
        let mut p = params();
        p["order_type"]["kind"] = json!("MARKET");
        assert_eq!(
            parse_request(&p, "DUX".into(), true).unwrap_err().code,
            "ORDER_NOT_ALLOWED",
            "ザラ場の成行は出さない"
        );
        let mut p = params();
        p["order_type"] = json!({"kind": "MARKET", "session": "OPEN", "valid": "DAY"});
        assert_eq!(
            parse_request(&p, "DUX".into(), true).unwrap().limit_price,
            None
        );
        p["order_type"]["limit_price"] = json!("1000");
        assert_eq!(
            parse_request(&p, "DUX".into(), true).unwrap_err().code,
            "INVALID_PARAMS"
        );
        let mut p = params();
        p["quantity"] = json!(100);
        assert_eq!(
            parse_request(&p, "DUX".into(), true).unwrap_err().code,
            "INVALID_PARAMS"
        );
        let mut p = params();
        p["quantity"] = json!("1e2");
        assert!(parse_request(&p, "DUX".into(), true).is_err());
        let mut p = params();
        p["instrument"]["market"] = json!("US");
        assert!(parse_request(&p, "DUX".into(), true).is_err());
        let mut p = params();
        p["client_id"] = Value::Null;
        assert!(parse_request(&p, "DUX".into(), true).is_err());
        assert!(
            parse_request(&p, "DUX".into(), false).is_ok(),
            "what-if は client_id 不要"
        );
    }

    #[test]
    fn market_open_only_before_the_open_on_weekdays() {
        assert!(check_open_window(8 * 60, 3).is_ok());
        assert!(check_open_window(8 * 60 + 15, 3).is_ok());
        assert!(check_open_window(8 * 60 + 19, 3).is_ok());
        assert_eq!(
            check_open_window(8 * 60 + 20, 3).unwrap_err().code,
            "CUTOFF"
        );
        assert_eq!(check_open_window(9 * 60, 3).unwrap_err().code, "CUTOFF");
        assert_eq!(
            check_open_window(7 * 60 + 59, 3).unwrap_err().code,
            "CUTOFF"
        );
        assert_eq!(
            check_open_window(8 * 60 + 15, 6).unwrap_err().code,
            "CUTOFF"
        );
        assert_eq!(
            check_open_window(8 * 60 + 15, 7).unwrap_err().code,
            "CUTOFF"
        );
    }

    #[test]
    fn open_orders_are_the_pending_and_partial_ones() {
        let listed = json!({"orders": [{"state": "PENDING"}, {"state": "PARTIALLY_FILLED"},
            {"state": "CANCELLED"}, {"state": "FILLED"}, {"state": "REJECTED"}]});
        assert_eq!(count_open(&listed), 2);
        assert_eq!(count_open(&json!({})), 0);
    }

    #[test]
    fn connectivity_notices_are_not_rejections() {
        assert!(is_connectivity(1100));
        assert!(is_connectivity(2110));
        assert!(!is_connectivity(201), "201 は注文の断り");
        assert!(!is_soft(1100), "接続の知らせは、受付の警告としても読まない");
    }

    #[test]
    fn read_only_gateway_error_asks_for_a_human() {
        let n = ibapi::Notice {
            request_id: None,
            code: 321,
            message: "API interface is currently in Read-Only mode".into(),
            error_time: None,
            advanced_order_reject_json: String::new(),
        };
        let f = order_err(ibapi::Error::Notice(n));
        assert_eq!(f.code, "READ_ONLY_GATEWAY");
    }
}
