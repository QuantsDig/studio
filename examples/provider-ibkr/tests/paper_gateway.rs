//! ペーパーの IB Gateway に実際につなぐ統合確認。既定では動かない(`#[ignore]`)。
//!
//! ```
//! QRP_IBKR_PAPER=1 cargo test --test paper_gateway -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! 前提: IB Gateway がペーパー口座(`DU…`)でログイン済みで、ポート4002で待ち受け、
//! 「読み取り専用API」がオフ。環境変数:
//! - `QRP_IBKR_PORT`(既定 4002): 実際の Gateway のポート。
//! - `QRP_IBKR_TEST_SYMBOL`(既定 7203)・`QRP_IBKR_TEST_PRICE`(既定 1000): 発注に使う東証の銘柄と指値。
//!   **約定しない安いの指値**にすること(買い)。ペーパーでも約定すれば実際にペーパー口座の保有が増える。
//!
//! 口座番号・金額は出力に出さない(出すのは状態・コード・件数だけ)。

mod common;

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Proc, hello};
use serde_json::{Value, json};

const T: Duration = Duration::from_secs(60);

fn enabled() -> bool {
    std::env::var("QRP_IBKR_PAPER").is_ok_and(|v| v == "1")
}

fn gateway_port() -> u16 {
    std::env::var("QRP_IBKR_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(4002)
}

fn order(client_id: &str) -> Value {
    let symbol = std::env::var("QRP_IBKR_TEST_SYMBOL").unwrap_or_else(|_| "7203".into());
    let price = std::env::var("QRP_IBKR_TEST_PRICE").unwrap_or_else(|_| "1000".into());
    json!({"client_id": client_id, "instrument": {"market": "JP", "symbol": symbol}, "side": "BUY", "quantity": "100",
           "order_type": {"kind": "LIMIT", "session": "REGULAR", "valid": "DAY", "limit_price": price}})
}

/// 残高の購読が一括を終えて、印なしになるまで待って返す。
fn settled_balance(p: &mut Proc) -> Value {
    for _ in 0..40 {
        let b = p.call("account.balance", json!({}), T);
        if b["result"]["x-stale"] == false {
            return b["result"].clone();
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    panic!("残高が20秒たっても stale のまま");
}

fn unique(prefix: &str) -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    format!("{prefix}-{n}")
}

#[test]
#[ignore = "ペーパーの IB Gateway が要る(QRP_IBKR_PAPER=1)"]
fn paper_read_whatif_place_idempotent_cancel_fills() {
    if !enabled() {
        return;
    }
    let port = gateway_port().to_string();
    let mut p = Proc::start(&[
        "--port",
        &port,
        "--refresh-min-secs",
        "1",
        "--order-debounce-secs",
        "1",
        "--account-notify-min-secs",
        "1",
    ]);
    let t0 = std::time::Instant::now();
    let hello_reply = p.call("hello", hello(2), T);
    assert!(hello_reply["result"].is_object());
    let instance_id = hello_reply["result"]["instance"]["id"].clone();
    assert!(instance_id.is_string());
    assert!(hello_reply["result"]["instance"]["started_at"].is_string());
    assert!(
        hello_reply["result"]["now"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert!(
        t0.elapsed() < Duration::from_secs(3),
        "hello は接続を待たず即返す"
    );
    // 起動直後の最初の呼び出しは、短い猶予のあいだ接続と最初の一括を待つ(NOT_READY で落とさない)
    let first = p.call("account.balance", json!({}), T);
    assert!(first["result"]["balances"].is_array(), "{first}");
    assert_eq!(first["result"]["x-stale"], false, "{first}");
    p.wait_event(T, |e| e["event"] == "session" && e["data"]["state"] == "UP");
    p.call("subscribe", json!({"topics": [{"topic": "account"}]}), T);
    // account 通知は account.balance の結果と同じ形(balances と as_of)
    let n = p.wait_event(T, |e| e["event"] == "account");
    assert!(
        n["data"]["balances"].is_array() && n["data"]["as_of"].is_string(),
        "{n}"
    );

    // 口座・保有・注文・約定の読み取り。残高は購読で持っているメモリの値で、as_of は受け取った時刻
    let bal = settled_balance(&mut p);
    assert!(bal["balances"][0]["currency"].is_string(), "{bal}");
    assert_eq!(bal["x-source"], "push");
    let as_of = bal["as_of"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(1500));
    let again = p.call("account.balance", json!({}), T);
    assert_eq!(
        again["result"]["as_of"],
        as_of.as_str(),
        "問い合わせず、同じ受け取り時刻のまま返る"
    );
    // refresh は最小間隔(--refresh-min-secs 1)を過ぎていれば会社の値を受け取り直す
    let r = p.call("account.balance", json!({"refresh": true}), T);
    assert!(
        r["result"]["as_of"].as_str().unwrap() > as_of.as_str(),
        "{r}"
    );
    let within = p.call("account.balance", json!({"refresh": true}), T);
    assert_eq!(
        within["result"]["as_of"], r["result"]["as_of"],
        "間隔の内側では as_of 不変"
    );
    let list = p.call("accounts.list", json!({}), T);
    let acct = &list["result"]["accounts"][0];
    assert_eq!(acct["env"], "PAPER", "{list}");
    assert_eq!(acct["identified"], true);
    assert!(acct["base_currency"].is_string(), "{list}");
    assert!(
        acct["currencies"]
            .as_array()
            .unwrap()
            .contains(&acct["base_currency"]),
        "{list}"
    );
    assert!(acct.get("x-paper").is_none() && acct.get("unavailable").is_none());
    // 買付余力・純資産は基準通貨の行だけ(他の通貨の行から省く)
    let rows = bal["balances"].as_array().unwrap();
    assert!(rows[0]["buying_power"].is_string() && rows[0]["net_liquidation"].is_string());
    for r in &rows[1..] {
        assert!(r.get("buying_power").is_none() && r.get("net_liquidation").is_none());
    }
    let pos = p.call("account.positions", json!({}), T);
    assert!(pos["result"]["positions"].is_array());
    let fills = p.call("fills.list", json!({}), T);
    assert!(fills["result"]["fills"].is_array());

    // what-if: 発注せずに手数料と証拠金の変化が返る
    let cid = unique("qrp-test-it");
    let w = p.call("x-ibkr.orders.whatif", order(&cid), T);
    assert!(w["result"]["commission"]["amount"].is_string(), "{w}");
    assert!(
        w["result"]["margin"]["initial"]["change"].is_string(),
        "{w}"
    );
    let listed = p.call("orders.list", json!({"client_id": cid}), T);
    assert_eq!(
        listed["result"]["orders"].as_array().unwrap().len(),
        0,
        "what-if は注文を残さない"
    );

    // 発注(指値×当日)
    let placed = p.call("orders.place", order(&cid), T);
    assert_eq!(placed["result"]["client_id"], cid, "{placed}");
    assert_eq!(placed["result"]["state"], "PENDING", "{placed}");
    let broker_id = placed["result"]["broker_order_id"].clone();
    // 注文のあと、実数に「古くなった」印が付き、まとめて1回取り直されて消える
    let after = p.call("account.balance", json!({}), T);
    assert!(
        after["result"]["x-stale_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "ORDER_ACTIVITY"),
        "{after}"
    );
    let settled = settled_balance(&mut p);
    assert!(settled["as_of"].as_str().unwrap() >= as_of.as_str());

    // 同じ client_id の再送は新しい注文にならない
    let again = p.call("orders.place", order(&cid), T);
    assert_eq!(again["result"]["broker_order_id"], broker_id, "{again}");
    let listed = p.call("orders.list", json!({"client_id": cid}), T);
    assert_eq!(listed["result"]["orders"].as_array().unwrap().len(), 1);

    // OPG(寄付き指定)は出さない
    let mut opg = order(&unique("qrp-test-opg"));
    opg["order_type"]["session"] = json!("OPEN");
    assert_eq!(
        p.call("orders.place", opg, T)["error"]["code"],
        "ORDER_NOT_ALLOWED"
    );

    // 取消
    let cancelled = p.call("orders.cancel", json!({"client_id": cid}), T);
    assert_eq!(cancelled["result"]["state"], "CANCELLED", "{cancelled}");
    let again = p.call("orders.cancel", json!({"client_id": cid}), T);
    assert_eq!(again["error"]["code"], "CANCEL_NOT_ALLOWED");

    // 約定の取得(この注文は約定しない)
    let fills = p.call("fills.list", json!({}), T);
    let mine = fills["result"]["fills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["client_id"] == cid)
        .count();
    assert_eq!(mine, 0);
    assert_eq!(p.close_and_wait(), Some(0));
}

/// 127.0.0.1:`listen` で待ち受け、`target` へ中継する。`cut` が true の間は、つながっている中継を切り、
/// 新しい接続を受けても即座に閉じる(ネットワーク断の模擬)。
struct Proxy {
    cut: Arc<AtomicBool>,
}

impl Proxy {
    fn start(listen: u16, target: u16) -> Proxy {
        let cut = Arc::new(AtomicBool::new(false));
        let live: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let listener = TcpListener::bind(("127.0.0.1", listen))
            .expect("プロキシのポートが使えない(7497が空いていること)");
        {
            let (cut, live) = (cut.clone(), live.clone());
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(100));
                    if cut.load(Ordering::SeqCst) {
                        for s in live.lock().unwrap().drain(..) {
                            let _ = s.shutdown(Shutdown::Both);
                        }
                    }
                }
            });
        }
        let cut2 = cut.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                if cut2.load(Ordering::SeqCst) {
                    continue;
                }
                let Ok(up) = TcpStream::connect(("127.0.0.1", target)) else {
                    continue;
                };
                live.lock()
                    .unwrap()
                    .extend([client.try_clone().unwrap(), up.try_clone().unwrap()]);
                for (mut a, mut b) in [
                    (client.try_clone().unwrap(), up.try_clone().unwrap()),
                    (up, client),
                ] {
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 65536];
                        while let Ok(n) = a.read(&mut buf) {
                            if n == 0 || b.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                        let _ = a.shutdown(Shutdown::Both);
                        let _ = b.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        Proxy { cut }
    }
}

#[test]
#[ignore = "ペーパーの IB Gateway が要る(QRP_IBKR_PAPER=1)。ポート7497を使う"]
fn paper_reconnects_after_a_network_cut_and_resyncs_orders() {
    if !enabled() {
        return;
    }
    let proxy = Proxy::start(7497, gateway_port());
    let mut p = Proc::start(&["--port", "7497"]);
    assert!(p.call("hello", hello(2), T)["result"].is_object());
    p.wait_event(T, |e| e["event"] == "session" && e["data"]["state"] == "UP");
    p.call("subscribe", json!({"topics": [{"topic": "orders"}]}), T);
    let before = settled_balance(&mut p);

    let cid = unique("qrp-test-rc");
    let placed = p.call("orders.place", order(&cid), T);
    assert_eq!(placed["result"]["state"], "PENDING", "{placed}");
    let epoch_before = p.call("hello", hello(2), T)["result"]["epoch"].clone();

    // 断
    proxy.cut.store(true, Ordering::SeqCst);
    p.wait_event(T, |e| {
        e["event"] == "session" && e["data"]["state"] == "DOWN"
    });
    // 残高はメモリの最後の値を、切断の印つきで返す(as_of は古いまま)
    let stale = p.call("account.balance", json!({}), T);
    assert_eq!(stale["result"]["as_of"], before["as_of"], "{stale}");
    assert_eq!(stale["result"]["x-stale"], true);
    assert!(
        stale["result"]["x-stale_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "LINK_DOWN")
    );
    let r = p.call("orders.list", json!({}), T);
    assert_eq!(
        r["error"]["code"], "NOT_READY",
        "切れている間は黙って溜めない: {r}"
    );
    assert_eq!(r["error"]["retryable"], true);
    let r = p.call("orders.place", order(&unique("qrp-test-down")), T);
    assert_eq!(r["error"]["code"], "NOT_READY");

    // 復旧: 自動で再接続し、epoch が変わり、未完了注文のスナップショットが流れる
    proxy.cut.store(false, Ordering::SeqCst);
    let up = p.wait_event(Duration::from_secs(120), |e| {
        e["event"] == "session" && e["data"]["state"] == "UP" && e["epoch"] != epoch_before
    });
    assert_ne!(up["epoch"], epoch_before);
    // 購読が張り直され、残高の印が消えて、受け取り時刻が進む
    let back = settled_balance(&mut p);
    assert!(
        back["as_of"].as_str().unwrap() > before["as_of"].as_str().unwrap(),
        "{back}"
    );
    let snap = p.wait_event(T, |e| {
        e["event"] == "orders" && e["data"]["snapshot"] == true
    });
    let has = snap["data"]["orders"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["client_id"] == cid && o["state"] == "PENDING");
    assert!(has, "再同期のスナップショットに未完了の注文がある");

    // 再接続後も使える。後始末の取消
    let cancelled = p.call("orders.cancel", json!({"client_id": cid}), T);
    assert_eq!(cancelled["result"]["state"], "CANCELLED", "{cancelled}");
    assert_eq!(p.close_and_wait(), Some(0));
}
