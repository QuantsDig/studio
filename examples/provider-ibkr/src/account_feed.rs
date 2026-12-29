//! 口座の要約を購読で張りっぱなしにし、口座・通貨ごとの最新値をプロバイダーのメモリに持つ。
//!
//! - 接続がつながっている間、口座要約の購読は**1本**だけ(同時購読数の上限は未確認なので増やさない)。
//!   値が変わるたびに IBKR が流す行でメモリを更新する。`account.balance` はこのメモリを返す(会社へ問い合わせない)。
//! - `as_of` は「IBKR の値をこのプロバイダーが受け取った時刻」。呼び出された時刻ではない。
//!   複数の欄を使うので、使った欄のうち**最も古い**受け取り時刻にする。
//! - 注文の更新(`order_update_stream`)が届いたら、実数に「古くなった」印(`ORDER_ACTIVITY`)を付け、
//!   少し待ってから購読を張り直して取り直す(約定ごとには読まず、1回にまとめる)。
//! - 再接続(`epoch` の更新)では購読を張り直し、最初の一括が終わるまで `RESYNCING` の印を付ける。
//!   切断中は最後の値を `LINK_DOWN` の印つきで返す(`as_of` は古いまま)。
//! - `account` の通知は `account.balance` の結果と同じ形で、間隔の下限(設定)で間引く。

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ibapi::accounts::types::AccountGroup;
use ibapi::accounts::{AccountSummaryResult, AccountSummaryTags};
use ibapi::subscriptions::SubscriptionItem;
use serde_json::{Value, json};

use crate::{Fail, Shared, now_utc};

/// 口座要約の購読で求める欄。`$LEDGER:ALL` は通貨ごとの現金などを返す。
const TAGS: [&str; 4] = [
    AccountSummaryTags::TOTAL_CASH_VALUE,
    AccountSummaryTags::BUYING_POWER,
    AccountSummaryTags::NET_LIQUIDATION,
    "$LEDGER:ALL",
];
const LEDGER_CASH: &str = "$LEDGER-CashBalance";
/// 通貨別の行に混ざる、基準通貨への換算の合計を表す擬似の通貨名。
const PSEUDO_BASE: &str = "BASE";
const REFRESH_WAIT: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(300);

#[derive(Debug, Clone)]
pub struct FeedSettings {
    /// `refresh: true` が会社へ取り直しに行く間隔の下限。内側なら as_of 不変で返す。
    pub refresh_min: Duration,
    /// `account` 通知の間隔の下限。
    pub notify_min: Duration,
    /// 注文の更新を受けてから、取り直すまでの待ち(その間の更新は1回にまとまる)。
    pub order_debounce: Duration,
}

impl Default for FeedSettings {
    fn default() -> Self {
        Self {
            refresh_min: Duration::from_secs(5),
            notify_min: Duration::from_secs(10),
            order_debounce: Duration::from_secs(3),
        }
    }
}

#[derive(Debug, Clone)]
struct Cell {
    value: String,
    /// 受け取った時刻(RFC 3339、UTC)。
    at: String,
}

#[derive(Default)]
pub struct AccountCache {
    /// 口座 → (欄, 通貨) → 値。
    rows: BTreeMap<String, BTreeMap<(String, String), Cell>>,
    link_up: bool,
    /// 現在の購読の最初の一括が終わったか。
    synced: bool,
    dirty_since: Option<Instant>,
    last_sync: Option<Instant>,
    /// 一括が終わるたびに増える(`refresh` の待ちに使う)。
    generation: u64,
    refresh_wanted: bool,
    /// 管理口座が1つのときのその口座(`account` を省いた呼び出しの宛先)。切断中も覚えている。
    default_account: Option<String>,
    notify_pending: bool,
    last_notified: Option<Instant>,
}

impl AccountCache {
    fn update(&mut self, account: &str, tag: &str, currency: &str, value: &str, at: &str) {
        self.rows.entry(account.to_string()).or_default().insert(
            (tag.to_string(), currency.to_string()),
            Cell {
                value: value.to_string(),
                at: at.to_string(),
            },
        );
        self.notify_pending = true;
    }

    fn stale_reasons(&self) -> Vec<&'static str> {
        let mut r = Vec::new();
        if !self.link_up {
            r.push("LINK_DOWN");
        } else if !self.synced {
            r.push("RESYNCING");
        }
        if self.dirty_since.is_some() {
            r.push("ORDER_ACTIVITY");
        }
        r
    }

    /// 口座の通貨と基準通貨(`accounts.list` 用)。要約をまだ受け取っていなければ None。
    fn account_info(&self, account: &str) -> Option<(Vec<String>, String)> {
        let v = self.balances_json(account)?;
        let rows = v["balances"].as_array()?;
        let currencies: Vec<String> = rows
            .iter()
            .filter_map(|r| r["currency"].as_str().map(str::to_string))
            .collect();
        let base = currencies.first()?.clone(); // 基準通貨が先頭
        Some((currencies, base))
    }

    /// `account.balance` と同じ形。値が無ければ None。
    fn balances_json(&self, account: &str) -> Option<Value> {
        let cells = self.rows.get(account)?;
        let get = |tag: &str, ccy: &str| cells.get(&(tag.to_string(), ccy.to_string()));
        let base = cells
            .iter()
            .find(|((tag, _), _)| tag == AccountSummaryTags::BUYING_POWER)
            .or_else(|| {
                cells
                    .iter()
                    .find(|((tag, _), _)| tag == AccountSummaryTags::TOTAL_CASH_VALUE)
            })
            .map(|((_, ccy), _)| ccy.clone())?;
        let mut currencies: Vec<String> = cells
            .keys()
            .filter(|(tag, ccy)| tag == LEDGER_CASH && ccy != PSEUDO_BASE)
            .map(|(_, ccy)| ccy.clone())
            .collect();
        if !currencies.contains(&base) {
            currencies.push(base.clone());
        }
        currencies.sort();
        currencies.sort_by_key(|c| *c != base); // 基準通貨を先頭に
        let mut used: Vec<String> = Vec::new();
        let mut balances = Vec::new();
        for ccy in &currencies {
            let mut row = serde_json::Map::new();
            row.insert("currency".into(), json!(ccy));
            // 取れない欄は省き、理由を `unavailable` に添える(基準通貨の行だけが持つ欄は、他の行では対象外)。
            let mut unavailable = serde_json::Map::new();
            let mut put = |key: &str, cell: Option<&Cell>| match cell {
                Some(c) => {
                    row.insert(key.into(), json!(c.value));
                    used.push(c.at.clone());
                }
                None => {
                    unavailable.insert(key.into(), json!("NOT_READY"));
                }
            };
            let ledger = get(LEDGER_CASH, ccy);
            if ccy == &base {
                put(
                    "cash",
                    ledger.or(get(AccountSummaryTags::TOTAL_CASH_VALUE, ccy)),
                );
                put("buying_power", get(AccountSummaryTags::BUYING_POWER, ccy));
                put(
                    "net_liquidation",
                    get(AccountSummaryTags::NET_LIQUIDATION, ccy),
                );
                // 全通貨を基準通貨に換算した現金の合計(基準通貨の行の `cash` は、その通貨の現金だけ)。
                put(
                    "x-total_cash_value",
                    get(AccountSummaryTags::TOTAL_CASH_VALUE, ccy),
                );
            } else {
                put("cash", ledger);
            }
            unavailable.remove("x-total_cash_value"); // 拡張の欄は、無くても「取れない」とは言わない
            if !unavailable.is_empty() {
                row.insert("unavailable".into(), Value::Object(unavailable));
            }
            balances.push(Value::Object(row));
        }
        // 使った欄のうち最も古い受け取り時刻(RFC 3339 の UTC は文字列の順が時刻の順)。
        let as_of = used.iter().min()?.clone();
        let reasons = self.stale_reasons();
        Some(json!({
            "account": account,
            "balances": balances,
            "as_of": as_of,
            "method": "auto",
            "x-source": "push",
            "x-stale": !reasons.is_empty(),
            "x-stale_reasons": reasons,
        }))
    }
}

pub struct Feed {
    pub settings: FeedSettings,
    cache: Mutex<AccountCache>,
    cv: Condvar,
}

impl Feed {
    pub fn new(settings: FeedSettings) -> Self {
        Self {
            settings,
            cache: Mutex::new(AccountCache::default()),
            cv: Condvar::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, AccountCache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn account_info(&self, account: &str) -> Option<(Vec<String>, String)> {
        self.lock().account_info(account)
    }

    /// つながっていて、最初の一括を受け終えて、値がある。
    pub fn is_synced(&self) -> bool {
        let c = self.lock();
        c.link_up && c.synced && !c.rows.is_empty()
    }

    /// 自分が出した注文・取消・約定など、実数を古くする出来事。取り直しは1回にまとまる。
    pub fn mark_dirty(&self) {
        let mut c = self.lock();
        if c.dirty_since.is_none() {
            c.dirty_since = Some(Instant::now());
        }
        c.notify_pending = true;
    }

    fn set_link(&self, up: bool) {
        let mut c = self.lock();
        if c.link_up != up {
            c.link_up = up;
            c.notify_pending = true;
        }
    }

    fn begin_sync(&self) {
        let mut c = self.lock();
        c.link_up = true;
        c.synced = false;
        c.dirty_since = None;
        c.notify_pending = true;
    }

    fn end_sync(&self) {
        let mut c = self.lock();
        c.synced = true;
        c.last_sync = Some(Instant::now());
        c.generation += 1;
        c.notify_pending = true;
        self.cv.notify_all();
    }

    /// 購読を張り直すべきか(取り直しの要求、または注文の更新から待ちを過ぎた)。
    fn take_resubscribe(&self) -> bool {
        let mut c = self.lock();
        if c.refresh_wanted {
            c.refresh_wanted = false;
            return true;
        }
        c.dirty_since
            .is_some_and(|t| t.elapsed() >= self.settings.order_debounce)
    }

    /// `account.balance`。メモリの値を返す。`refresh` が真で、最後の取り直しから下限を過ぎていれば、
    /// 購読を張り直して会社の値を受け取り直す。下限の内側なら as_of 不変でそのまま返す。
    pub fn balance(&self, account: Option<&str>, refresh: bool) -> Result<Value, Fail> {
        if refresh {
            let mut c = self.lock();
            let due = c
                .last_sync
                .is_none_or(|t| t.elapsed() >= self.settings.refresh_min);
            if due && c.link_up {
                let gen0 = c.generation;
                c.refresh_wanted = true;
                let _ = self
                    .cv
                    .wait_timeout_while(c, REFRESH_WAIT, |c| c.generation == gen0)
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
        let c = self.lock();
        let account = match account.or(c.default_account.as_deref()) {
            Some(a) => a.to_string(),
            None => match c.rows.len() {
                0 => {
                    return Err(Fail::new(
                        "NOT_READY",
                        "口座の値をまだ受け取っていません(接続を待っています)",
                    ));
                }
                1 => c.rows.keys().next().cloned().unwrap_or_default(),
                _ => {
                    return Err(Fail::new(
                        "ACCOUNT_AMBIGUOUS",
                        "口座が複数あります。account を指定してください",
                    ));
                }
            },
        };
        c.balances_json(&account).ok_or_else(|| {
            Fail::new(
                "NOT_READY",
                "その口座の値をまだ受け取っていません(接続を待っています)",
            )
        })
    }

    /// 購読者がいて、通知すべき変化があり、間隔の下限を過ぎていれば `account` を流す。
    fn maybe_notify(&self, sh: &Shared) {
        if !sh.subscribed("account") {
            return;
        }
        let payloads: Vec<Value> = {
            let mut c = self.lock();
            let due = c.notify_pending
                && c.last_notified
                    .is_none_or(|t| t.elapsed() >= self.settings.notify_min)
                // 最初の一括の途中では流さない(切断中の印は流す)。
                && (c.synced || !c.link_up);
            if !due {
                return;
            }
            c.notify_pending = false;
            c.last_notified = Some(Instant::now());
            c.rows.keys().filter_map(|a| c.balances_json(a)).collect()
        };
        for p in payloads {
            sh.event("account", p);
        }
    }
}

/// 行を持つ口座。通貨別の行(`$LEDGER-…`)は、`account` 欄が口座IDでなく(実機で確認)、グループ全体の
/// 集計なので、管理口座が1つのときだけその口座の行とみなす。複数あるときは口座に結べないので持たない。
fn row_account<'a>(managed: &'a [String], row_account: &str, tag: &str) -> Option<&'a str> {
    if let Some(a) = managed.iter().find(|a| *a == row_account) {
        return Some(a);
    }
    (tag.starts_with("$LEDGER") && managed.len() == 1).then(|| managed[0].as_str())
}

/// 常駐のスレッド。接続ごとに口座要約を1本、注文の更新を1本購読する。
pub fn run(sh: Arc<Shared>) {
    let feed = &sh.feed;
    while !sh.stopping.load(Ordering::Relaxed) {
        let Ok(client) = sh.client() else {
            feed.set_link(false);
            feed.maybe_notify(&sh);
            thread::sleep(TICK);
            continue;
        };
        let epoch = sh.epoch_number();
        let sub = match client.account_summary(&AccountGroup("All".to_string()), &TAGS) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ibkr: 口座要約の購読に失敗: {e}");
                thread::sleep(Duration::from_secs(1));
                continue;
            }
        };
        let subscribed_at = std::time::Instant::now();
        let orders = client.order_update_stream().ok();
        // 管理口座の行だけを持つ(グループ全体の集計の行は持たない)。
        let managed: Vec<String> = client.handshake_managed_accounts().to_vec();
        feed.lock().default_account = (managed.len() == 1).then(|| managed[0].clone());
        feed.begin_sync();
        loop {
            if sh.stopping.load(Ordering::Relaxed)
                || !client.is_connected()
                || sh.epoch_number() != epoch
            {
                feed.set_link(false);
                break;
            }
            if feed.take_resubscribe() {
                break;
            }
            match sub.next_timeout(TICK) {
                Some(Ok(SubscriptionItem::Data(AccountSummaryResult::Summary(s)))) => {
                    if let Some(account) = row_account(&managed, &s.account, &s.tag) {
                        feed.lock()
                            .update(account, &s.tag, &s.currency, &s.value, &now_utc());
                    }
                    sh.layer3_data(subscribed_at);
                }
                Some(Ok(SubscriptionItem::Data(AccountSummaryResult::End))) => feed.end_sync(),
                Some(Ok(SubscriptionItem::Notice(n))) => {
                    if crate::saw_code(n.code) {
                        sh.disclaimer_seen();
                    }
                }
                Some(Err(e)) => {
                    if let ibapi::Error::Notice(n) = &e
                        && crate::saw_code(n.code)
                    {
                        sh.disclaimer_seen();
                    }
                    eprintln!("ibkr: 口座要約の購読が止まりました: {e}");
                    feed.set_link(false);
                    break;
                }
                None => {
                    if sub.is_terminated() {
                        feed.set_link(false);
                        break;
                    }
                }
            }
            if let Some(o) = &orders {
                while let Some(item) = o.try_next() {
                    if item.is_ok() {
                        feed.mark_dirty();
                    }
                }
            }
            feed.maybe_notify(&sh);
        }
        sub.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(ms: (u64, u64, u64)) -> Feed {
        Feed::new(FeedSettings {
            refresh_min: Duration::from_millis(ms.0),
            notify_min: Duration::from_millis(ms.1),
            order_debounce: Duration::from_millis(ms.2),
        })
    }

    /// 合成の値(実口座の値ではない)で、円が基準通貨・ドルの現金もある口座を作る。
    fn filled(f: &Feed, at: &str) {
        let mut c = f.lock();
        for (tag, ccy, v) in [
            ("BuyingPower", "JPY", "4000"),
            ("NetLiquidation", "JPY", "2000"),
            ("TotalCashValue", "JPY", "2500"),
            ("$LEDGER-CashBalance", "JPY", "1000"),
            ("$LEDGER-CashBalance", "USD", "3"),
            ("$LEDGER-CashBalance", "BASE", "2500"),
            ("$LEDGER-Currency", "JPY", "JPY"),
        ] {
            c.update("ACC1", tag, ccy, v, at);
        }
    }

    #[test]
    fn ledger_rows_go_to_the_only_managed_account() {
        let one = vec!["ACC1".to_string()];
        let two = vec!["ACC1".to_string(), "ACC2".to_string()];
        assert_eq!(row_account(&one, "ACC1", "BuyingPower"), Some("ACC1"));
        assert_eq!(row_account(&one, "", "$LEDGER-CashBalance"), Some("ACC1"));
        assert_eq!(
            row_account(&one, "", "BuyingPower"),
            None,
            "口座の行でない要約は持たない"
        );
        assert_eq!(row_account(&two, "", "$LEDGER-CashBalance"), None);
        assert_eq!(row_account(&two, "ACC2", "NetLiquidation"), Some("ACC2"));
    }

    #[test]
    fn balances_have_a_row_per_currency_and_the_base_row_carries_buying_power() {
        let f = feed((0, 0, 0));
        filled(&f, "2026-11-21T00:00:00Z");
        f.begin_sync();
        f.end_sync();
        let v = f.balance(None, false).unwrap();
        let rows = v["balances"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "BASE の擬似通貨は行にしない");
        assert_eq!(rows[0]["currency"], "JPY");
        assert_eq!(rows[0]["cash"], "1000");
        assert_eq!(rows[0]["buying_power"], "4000");
        assert_eq!(rows[0]["net_liquidation"], "2000");
        assert_eq!(rows[0]["x-total_cash_value"], "2500");
        assert!(rows[0].get("unavailable").is_none());
        assert_eq!(rows[1]["currency"], "USD");
        assert_eq!(rows[1]["cash"], "3");
        assert!(rows[1].get("buying_power").is_none());
        assert!(rows[1].get("net_liquidation").is_none());
        assert!(
            rows[1].get("unavailable").is_none(),
            "基準通貨の行だけの欄は、他の行で「取れない」と言わない"
        );
        assert_eq!(v["method"], "auto");
        assert_eq!(v["x-source"], "push");
        assert_eq!(v["x-stale"], false);
    }

    #[test]
    fn a_missing_base_field_is_omitted_with_its_reason_and_account_info_lists_currencies() {
        let f = feed((0, 0, 0));
        {
            let mut c = f.lock();
            c.update("ACC1", "BuyingPower", "JPY", "4000", "2026-11-21T00:00:00Z");
            c.update(
                "ACC1",
                "$LEDGER-CashBalance",
                "JPY",
                "1000",
                "2026-11-21T00:00:00Z",
            );
            c.update(
                "ACC1",
                "$LEDGER-CashBalance",
                "USD",
                "3",
                "2026-11-21T00:00:00Z",
            );
        }
        f.begin_sync();
        f.end_sync();
        let v = f.balance(None, false).unwrap();
        let base = &v["balances"][0];
        assert!(
            base.get("net_liquidation").is_none(),
            "取れない欄は省く(0で埋めない)"
        );
        assert_eq!(base["unavailable"]["net_liquidation"], "NOT_READY");
        assert_eq!(
            f.account_info("ACC1"),
            Some((
                vec!["JPY".to_string(), "USD".to_string()],
                "JPY".to_string()
            ))
        );
        assert_eq!(f.account_info("NOPE"), None);
    }

    #[test]
    fn as_of_is_the_oldest_received_time_of_the_used_cells() {
        let f = feed((0, 0, 0));
        filled(&f, "2026-11-21T00:00:00Z");
        f.lock()
            .update("ACC1", "BuyingPower", "JPY", "4100", "2026-11-21T00:05:00Z");
        f.begin_sync();
        f.end_sync();
        let v = f.balance(None, false).unwrap();
        assert_eq!(v["as_of"], "2026-11-21T00:00:00Z");
        assert_eq!(v["balances"][0]["buying_power"], "4100");
    }

    #[test]
    fn stale_reasons_follow_the_link_resync_and_order_activity() {
        let f = feed((0, 0, 0));
        filled(&f, "2026-11-21T00:00:00Z");
        let reasons = |f: &Feed| f.balance(None, false).unwrap()["x-stale_reasons"].clone();
        assert_eq!(reasons(&f), json!(["LINK_DOWN"]), "購読が張られる前");
        f.begin_sync();
        assert_eq!(reasons(&f), json!(["RESYNCING"]));
        f.end_sync();
        assert_eq!(reasons(&f), json!([]));
        f.mark_dirty();
        assert_eq!(reasons(&f), json!(["ORDER_ACTIVITY"]));
        f.set_link(false);
        // 切断中でも最後の値を返す(as_of は古いまま)。
        let v = f.balance(None, false).unwrap();
        assert_eq!(v["x-stale_reasons"], json!(["LINK_DOWN", "ORDER_ACTIVITY"]));
        assert_eq!(v["as_of"], "2026-11-21T00:00:00Z");
    }

    #[test]
    fn nothing_received_is_not_ready_and_two_accounts_are_ambiguous() {
        let f = feed((0, 0, 0));
        assert_eq!(f.balance(None, false).unwrap_err().code, "NOT_READY");
        filled(&f, "2026-11-21T00:00:00Z");
        f.lock()
            .update("ACC2", "BuyingPower", "JPY", "1", "2026-11-21T00:00:00Z");
        assert_eq!(
            f.balance(None, false).unwrap_err().code,
            "ACCOUNT_AMBIGUOUS"
        );
        assert!(f.balance(Some("ACC1"), false).is_ok());
        assert!(f.balance(Some("ACC1"), false).is_ok());
        assert_eq!(
            f.balance(Some("NOPE"), false).unwrap_err().code,
            "NOT_READY"
        );
    }

    #[test]
    fn order_updates_within_the_debounce_make_one_refetch() {
        let f = feed((0, 0, 40));
        filled(&f, "2026-11-21T00:00:00Z");
        f.begin_sync();
        f.end_sync();
        assert!(!f.take_resubscribe());
        f.mark_dirty();
        f.mark_dirty(); // 約定ごとの更新は、最初の1回の時刻に畳まれる
        assert!(!f.take_resubscribe(), "待ちの内側");
        std::thread::sleep(Duration::from_millis(60));
        assert!(f.take_resubscribe());
        f.begin_sync(); // 張り直すと印が消える
        assert!(!f.take_resubscribe());
    }

    #[test]
    fn refresh_inside_the_minimum_interval_returns_the_same_as_of_without_waking_the_feed() {
        let f = feed((60_000, 0, 0));
        filled(&f, "2026-11-21T00:00:00Z");
        f.begin_sync();
        f.end_sync();
        let v = f.balance(None, true).unwrap();
        assert_eq!(v["as_of"], "2026-11-21T00:00:00Z");
        assert!(!f.take_resubscribe(), "下限の内側では取り直しを要求しない");
    }

    #[test]
    fn refresh_past_the_interval_wakes_the_feed_and_waits_for_the_next_sync() {
        let f = Arc::new(feed((0, 0, 0)));
        filled(&f, "2026-11-21T00:00:00Z");
        f.begin_sync();
        f.end_sync();
        std::thread::sleep(Duration::from_millis(5));
        let f2 = f.clone();
        let h = std::thread::spawn(move || f2.balance(None, true).unwrap());
        // 購読スレッドの役: 取り直しの要求を見て、新しい値を受け取り、一括の終わりを知らせる。
        for _ in 0..200 {
            if f.take_resubscribe() {
                f.begin_sync();
                f.lock()
                    .update("ACC1", "BuyingPower", "JPY", "4200", "2026-11-21T00:10:00Z");
                f.end_sync();
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let v = h.join().unwrap();
        assert_eq!(v["balances"][0]["buying_power"], "4200");
        assert_eq!(v["x-stale"], false);
    }
}
