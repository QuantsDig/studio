//! IBKR のペーパー口座で、為替(IDEALPRO)の気配が届く間隔と遅れを数える(注文はしない)。
//!
//! 2つの受け方を同時に数える:
//! - `mkt`: reqMktData(トップの気配。IBKR の文書では FX は 5ms ごとのまとめ)。Bid・Ask が別々に届く。
//!   取引元の時刻は付かない。
//! - `tbt`: reqTickByTickData の BidAsk(1件ずつ)。取引元の時刻が付く(IBKR は秒の単位で送る見込み。
//!   小数の秒が来るかも数える)。
//!
//! 出すのは件数・間隔(ms)・値が変わらなかった割合・スプレッド(pips)・取引元の時刻との差(ms)だけ。
//! 気配の値そのものは標準出力にもファイルにも書かない(IBKR のデータは本人の手元だけ)。
//!
//! 守り: つなぐ先はこの機械(127.0.0.1)のペーパー用ポート(4002・7497)だけ。つないだ口座が全部
//! ペーパー(`DU…`)でなければ何も受けずに終わる。注文・取消の呼び出しはコードに無い。

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ibapi::client::blocking::Client;
use ibapi::contracts::Contract;
use ibapi::contracts::tick_types::TickType;
use ibapi::market_data::IgnoreSize;
use ibapi::market_data::realtime::TickTypes;
use serde_json::{Value, json};

const PAPER_PORTS: [u16; 2] = [4002, 7497];

struct Args {
    host: String,
    port: u16,
    client_id: i32,
    seconds: u64,
    pairs: Vec<(String, String)>,
    mkt: bool,
    tbt: bool,
    out: Option<String>,
}

fn usage() -> ! {
    eprintln!(
        "使い方: ibkr-fx-probe [--port 4002] [--client-id 77] [--seconds 600] \
         [--pairs USD.JPY,EUR.JPY,GBP.JPY] [--mode both|mkt|tbt] [--out events.ndjson]"
    );
    std::process::exit(2)
}

fn parse_args() -> Args {
    let mut a = Args {
        host: "127.0.0.1".into(),
        port: 4002,
        client_id: 77,
        seconds: 600,
        pairs: vec![],
        mkt: true,
        tbt: true,
        out: None,
    };
    let mut pairs = "USD.JPY,EUR.JPY,GBP.JPY".to_string();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        let value = argv.get(i + 1).cloned().unwrap_or_else(|| usage());
        match argv[i].as_str() {
            "--host" => a.host = value,
            "--port" => a.port = value.parse().unwrap_or_else(|_| usage()),
            "--client-id" => a.client_id = value.parse().unwrap_or_else(|_| usage()),
            "--seconds" => a.seconds = value.parse().unwrap_or_else(|_| usage()),
            "--pairs" => pairs = value,
            "--mode" => match value.as_str() {
                "both" => (a.mkt, a.tbt) = (true, true),
                "mkt" => (a.mkt, a.tbt) = (true, false),
                "tbt" => (a.mkt, a.tbt) = (false, true),
                _ => usage(),
            },
            "--out" => a.out = Some(value),
            _ => usage(),
        }
        i += 2;
    }
    for p in pairs.split(',').filter(|p| !p.is_empty()) {
        let (base, quote) = p.split_once(['.', '_', '/']).unwrap_or_else(|| usage());
        a.pairs.push((base.to_uppercase(), quote.to_uppercase()));
    }
    if a.pairs.is_empty() || a.seconds == 0 {
        usage();
    }
    a
}

/// つなぐ先の守り: この機械のペーパー用ポートだけ。
fn endpoint_ok(host: &str, port: u16) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1") && PAPER_PORTS.contains(&port)
}

/// 口座がひとつ以上あり、全部ペーパー(`DU…`)。
fn paper_only(accounts: &[String]) -> bool {
    !accounts.is_empty() && accounts.iter().all(|a| a.starts_with("DU"))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn pip(quote: &str) -> f64 {
    if quote == "JPY" { 0.01 } else { 0.0001 }
}

/// 並べた値の分位(最も近い順位)。
fn quantile(sorted: &[f64], q: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let idx = ((sorted.len() - 1) as f64 * q).round() as usize;
    Some(sorted[idx.min(sorted.len() - 1)])
}

fn summary(values: &mut [f64]) -> Value {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let r = |v: Option<f64>| v.map(|x| (x * 100.0).round() / 100.0);
    json!({
        "n": values.len(),
        "p10": r(quantile(values, 0.10)), "p50": r(quantile(values, 0.50)),
        "p90": r(quantile(values, 0.90)), "p99": r(quantile(values, 0.99)),
        "max": r(values.last().copied()),
    })
}

/// 1つの受け方・1ペアの集計(値そのものは持たない)。
#[derive(Default)]
struct Tally {
    events: usize,
    unchanged: usize,
    last_rx: Option<Instant>,
    intervals_ms: Vec<f64>,
    spread_pips: Vec<f64>,
    /// 受けた時刻 − 取引元の時刻(ms)。tbt だけ。
    lag_ms: Vec<f64>,
    /// 取引元の時刻に、秒未満の端数があった件数。
    src_subsec: usize,
}

impl Tally {
    fn arrive(&mut self, changed: bool) {
        let now = Instant::now();
        if let Some(prev) = self.last_rx {
            self.intervals_ms
                .push(now.duration_since(prev).as_secs_f64() * 1000.0);
        }
        self.last_rx = Some(now);
        self.events += 1;
        if !changed {
            self.unchanged += 1;
        }
    }

    fn report(mut self, mode: &str, pair: &str, seconds: f64) -> Value {
        json!({
            "mode": mode, "pair": pair, "events": self.events,
            "per_sec": ((self.events as f64 / seconds) * 100.0).round() / 100.0,
            "unchanged_share": if self.events == 0 { Value::Null }
                else { json!(((self.unchanged as f64 / self.events as f64) * 1000.0).round() / 1000.0) },
            "interval_ms": summary(&mut self.intervals_ms),
            "spread_pips": summary(&mut self.spread_pips),
            "lag_ms": if self.lag_ms.is_empty() { Value::Null } else { summary(&mut self.lag_ms) },
            "src_subsec_share": if self.lag_ms.is_empty() { Value::Null }
                else { json!(((self.src_subsec as f64 / self.lag_ms.len() as f64) * 1000.0).round() / 1000.0) },
        })
    }
}

type Sink = Arc<Mutex<Option<std::fs::File>>>;

/// 1件ずつの記録(値は入れない)。GMO の同じ時間の記録と並べるため。
fn write_event(sink: &Sink, row: Value) {
    if let Some(f) = sink.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = writeln!(f, "{row}");
    }
}

/// The price of a market-data tick and its type. ibapi sends a Bid or Ask that comes with its
/// size (as IBKR sends them) as `PriceSize`, and only a price without a size as `Price`: both
/// are quotes. Reading `Price` alone counted no quote at all (2026-12-07: 0 in 10 minutes
/// while a plain reqMktData of the same account got about 2 a second).
fn quote_price(tick: &TickTypes) -> Option<(TickType, f64)> {
    match tick {
        TickTypes::Price(p) => Some((p.tick_type, p.price)),
        TickTypes::PriceSize(p) => Some((p.price_tick_type, p.price)),
        _ => None,
    }
}

fn run_mkt(
    client: Arc<Client>,
    contract: Contract,
    name: String,
    quote_ccy: String,
    until: Instant,
    sink: Sink,
) -> Tally {
    let mut t = Tally::default();
    let sub = match client.market_data(&contract).subscribe() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("mkt {name}: 購読できません: {e}");
            return t;
        }
    };
    let (mut bid, mut ask): (Option<f64>, Option<f64>) = (None, None);
    while Instant::now() < until {
        let Some(item) = sub.next_timeout(Duration::from_millis(500)) else {
            continue;
        };
        let tick = match item {
            Ok(ibapi::subscriptions::SubscriptionItem::Data(d)) => d,
            Ok(_) => continue,
            Err(e) => {
                eprintln!("mkt {name}: {e}");
                continue;
            }
        };
        let Some((tick_type, price)) = quote_price(&tick) else {
            continue;
        };
        let changed = match tick_type {
            TickType::Bid => bid.replace(price) != Some(price),
            TickType::Ask => ask.replace(price) != Some(price),
            _ => continue,
        };
        let rx = now_ms();
        t.arrive(changed);
        let spread = match (bid, ask) {
            (Some(b), Some(a)) => Some((a - b) / pip(&quote_ccy)),
            _ => None,
        };
        if let Some(s) = spread {
            t.spread_pips.push(s);
        }
        write_event(
            &sink,
            json!({"mode": "mkt", "pair": name, "rx_ms": rx, "changed": changed,
            "spread_pips": spread.map(|s| (s * 100.0).round() / 100.0)}),
        );
    }
    sub.cancel();
    t
}

fn run_tbt(
    client: Arc<Client>,
    contract: Contract,
    name: String,
    quote_ccy: String,
    until: Instant,
    sink: Sink,
) -> Tally {
    let mut t = Tally::default();
    let sub = match client.tick_by_tick(&contract, 0).bid_ask(IgnoreSize::Yes) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("tbt {name}: 購読できません: {e}");
            return t;
        }
    };
    let mut last: Option<(f64, f64)> = None;
    while Instant::now() < until {
        let Some(item) = sub.next_timeout(Duration::from_millis(500)) else {
            continue;
        };
        let q = match item {
            Ok(ibapi::subscriptions::SubscriptionItem::Data(d)) => d,
            Ok(_) => continue,
            Err(e) => {
                eprintln!("tbt {name}: {e}");
                continue;
            }
        };
        let rx = now_ms();
        let now = (q.bid_price, q.ask_price);
        let changed = last.replace(now) != Some(now);
        t.arrive(changed);
        let src_ms = (q.time.unix_timestamp_nanos() / 1_000_000) as i64;
        if q.time.nanosecond() != 0 {
            t.src_subsec += 1;
        }
        let lag = (rx - src_ms) as f64;
        t.lag_ms.push(lag);
        let spread = (q.ask_price - q.bid_price) / pip(&quote_ccy);
        t.spread_pips.push(spread);
        write_event(
            &sink,
            json!({"mode": "tbt", "pair": name, "rx_ms": rx, "src_ms": src_ms,
            "changed": changed, "spread_pips": (spread * 100.0).round() / 100.0}),
        );
    }
    sub.cancel();
    t
}

fn main() {
    let args = parse_args();
    if !endpoint_ok(&args.host, args.port) {
        eprintln!("つなぐ先はこの機械のペーパー用ポート(4002・7497)だけです");
        std::process::exit(2);
    }
    let client = match Client::connect(&format!("{}:{}", args.host, args.port), args.client_id) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("Gateway につながりません: {e}");
            std::process::exit(1);
        }
    };
    let accounts = client.managed_accounts().unwrap_or_default();
    if !paper_only(&accounts) {
        eprintln!("ペーパー口座(DU…)だけの Gateway ではないので、何も受けずに終わります");
        std::process::exit(1);
    }
    eprintln!(
        "ペーパー口座 {} 件、{} ペア、{} 秒数えます",
        accounts.len(),
        args.pairs.len(),
        args.seconds
    );
    let sink: Sink = Arc::new(Mutex::new(args.out.as_ref().map(|p| {
        std::fs::File::create(p).unwrap_or_else(|e| {
            eprintln!("{p} を作れません: {e}");
            std::process::exit(1)
        })
    })));
    let started = Instant::now();
    let until = started + Duration::from_secs(args.seconds);
    let mut handles = Vec::new();
    for (i, (base, quote)) in args.pairs.iter().enumerate() {
        let name = format!("{base}_{quote}");
        let contract = Contract::forex(base.as_str(), quote.as_str()).build();
        if args.mkt {
            let (c, k, n, q, s) = (
                client.clone(),
                contract.clone(),
                name.clone(),
                quote.clone(),
                sink.clone(),
            );
            handles.push((
                "mkt",
                name.clone(),
                thread::spawn(move || run_mkt(c, k, n, q, until, s)),
            ));
        }
        if args.tbt {
            // 同じ銘柄の tick-by-tick は15秒に1回までなので、ペアごとに少しずらす必要はないが、
            // 接続直後にまとめて頼まないよう1秒ずつ空ける。
            thread::sleep(Duration::from_millis(if i == 0 { 0 } else { 1000 }));
            let (c, k, n, q, s) = (
                client.clone(),
                contract.clone(),
                name.clone(),
                quote.clone(),
                sink.clone(),
            );
            handles.push((
                "tbt",
                name.clone(),
                thread::spawn(move || run_tbt(c, k, n, q, until, s)),
            ));
        }
    }
    let mut rows: BTreeMap<String, Value> = BTreeMap::new();
    for (mode, name, h) in handles {
        let tally = h.join().unwrap_or_default();
        let seconds = started.elapsed().as_secs_f64().max(1.0);
        rows.insert(format!("{name}/{mode}"), tally.report(mode, &name, seconds));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"seconds": args.seconds, "results": rows}))
            .unwrap_or_default()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_paper_ports() {
        assert!(endpoint_ok("127.0.0.1", 4002));
        assert!(endpoint_ok("localhost", 7497));
        assert!(!endpoint_ok("127.0.0.1", 4001));
        assert!(!endpoint_ok("127.0.0.1", 7496));
        assert!(!endpoint_ok("192.168.1.2", 4002));
    }

    #[test]
    fn only_paper_accounts() {
        assert!(paper_only(&["DU1234567".into()]));
        assert!(!paper_only(&[]));
        assert!(!paper_only(&["DU1".into(), "U2".into()]));
    }

    #[test]
    fn quantiles_and_pips() {
        let mut v = vec![5.0, 1.0, 3.0, 2.0, 4.0];
        let s = summary(&mut v);
        assert_eq!(s["p50"], 3.0);
        assert_eq!(s["max"], 5.0);
        assert_eq!(pip("JPY"), 0.01);
        assert_eq!(pip("USD"), 0.0001);
    }

    #[test]
    fn a_quote_with_its_size_is_read_as_a_quote() {
        use ibapi::market_data::realtime::{TickAttribute, TickPrice, TickPriceSize, TickSize};
        let sized = TickTypes::PriceSize(TickPriceSize {
            price_tick_type: TickType::Bid,
            price: 1.5,
            attributes: TickAttribute::default(),
            size_tick_type: TickType::BidSize,
            size: 1000.0,
        });
        assert_eq!(quote_price(&sized), Some((TickType::Bid, 1.5)));
        let bare = TickTypes::Price(TickPrice {
            tick_type: TickType::Ask,
            price: 2.5,
            attributes: TickAttribute::default(),
        });
        assert_eq!(quote_price(&bare), Some((TickType::Ask, 2.5)));
        let size = TickTypes::Size(TickSize {
            tick_type: TickType::BidSize,
            size: 1000.0,
        });
        assert_eq!(quote_price(&size), None);
    }

    #[test]
    fn unchanged_quotes_are_counted() {
        let mut t = Tally::default();
        t.arrive(true);
        t.arrive(false);
        t.arrive(false);
        let r = t.report("tbt", "USD_JPY", 1.0);
        assert_eq!(r["events"], 3);
        assert_eq!(r["unchanged_share"], 0.667);
        assert_eq!(r["interval_ms"]["n"], 2);
    }
}
