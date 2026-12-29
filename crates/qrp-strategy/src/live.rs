//! Live's foundation (docs/spec/live.md): the broker a Live account orders through, the
//! most a Strategy may buy, and the accounts and order records kept in the data root.
//!
//! A [`Broker`] reports what it can do ([`Capabilities`]) and the account's buying power;
//! the orders themselves are placed through the same trait. No broker is connected here:
//! an implementation (moomoo first) is a separate step, each real-account step needing the
//! user's approval.
//!
//! `accounts/a<n>/<version>.json` holds an account (appended on a change, the newest is
//! current, through [`qrp_data::versions`]) and `accounts/a<n>/orders.ndjson` the orders
//! placed through it, one line per state change, never rewritten.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use qrp_data::versions::{StoreError, VersionStore};
use qrp_engine::Decimal;
use serde::{Deserialize, Serialize};

/// What a broker can do, so that the quantity follows it instead of a fixed 100.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Capabilities {
    /// The smallest order unit through the API (100 for the supported brokers).
    pub min_unit: u64,
    /// Whether orders below `min_unit` are accepted through the API. moomoo's app takes 1
    /// share but its API rejected one (2026-10-30, `Board lot size ... 100 shares`), so it
    /// stays off until the API is confirmed to.
    pub odd_lot: bool,
}

impl Capabilities {
    /// The unit the quantity is rounded down to.
    pub fn unit(&self) -> u64 {
        if self.odd_lot {
            1
        } else {
            self.min_unit.max(1)
        }
    }

    /// `shares` rounded down to whole units.
    pub fn round_down(&self, shares: u64) -> u64 {
        shares - shares % self.unit()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Side {
    Buy,
    Sell,
}

/// An order to the open of the next session (a market order of the day's decision).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct OrderRequest {
    /// Ours; the broker is asked to hand it back, so a retry never orders twice.
    pub client_id: String,
    pub instrument: String,
    pub side: Side,
    pub shares: u64,
    /// The decision day D (`YYYY-MM-DD`).
    pub decision_day: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OrderState {
    Pending,
    Filled,
    Cancelled,
    Rejected,
}

/// One line of the order record.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct OrderRecord {
    pub request: OrderRequest,
    /// The broker's id, once it accepted.
    pub broker_id: Option<String>,
    pub state: OrderState,
    /// Filled shares and the average price in yen (decimal string), once any filled.
    pub filled_shares: u64,
    pub avg_price: Option<String>,
    /// The broker's message of a rejection.
    pub message: Option<String>,
    /// UTC, RFC 3339.
    pub at: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct BrokerHolding {
    pub instrument: String,
    pub shares: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BrokerError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for BrokerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for BrokerError {}

/// A broker account Live orders through.
pub trait Broker {
    fn capabilities(&self) -> Capabilities;
    /// The yen the account can buy with now.
    fn buying_power(&self) -> Result<Decimal, BrokerError>;
    fn holdings(&self) -> Result<Vec<BrokerHolding>, BrokerError>;
    /// Places the order, or returns the record of the one already placed under the same
    /// `client_id`. A size the broker does not take is rejected here, not sent.
    fn place(&self, request: &OrderRequest) -> Result<OrderRecord, BrokerError>;
    fn cancel(&self, client_id: &str) -> Result<OrderRecord, BrokerError>;
    fn orders(&self) -> Result<Vec<OrderRecord>, BrokerError>;
}

/// The most a Strategy may spend on BUYs: its own cash (the defined budget with its own
/// gains), never the account's whole balance, and no more than the account can buy with.
pub fn spendable(strategy_cash: Decimal, buying_power: Decimal) -> Decimal {
    strategy_cash.min(buying_power).max(Decimal::ZERO)
}

/// How far the strategies' wishes exceed the account: the yen that cannot be bought when
/// they all order at once, 0 when it suffices.
pub fn shortfall(wishes: &[Decimal], buying_power: Decimal) -> Decimal {
    let total: Decimal = wishes.iter().copied().sum();
    (total - buying_power.max(Decimal::ZERO)).max(Decimal::ZERO)
}

/// What an account does with the day's orders.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Mode {
    /// Reads the buying power and the holdings; places nothing.
    #[default]
    ReadOnly,
    /// Shows the day's orders and places them after the user confirms.
    Confirm,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BrokerKind {
    Moomoo,
    Tachibana,
    Ib,
}

/// One version of a Live account bound to one real account of a provider (provider.md): the
/// QRP side of the pair, with the budget QRP allots to it. No credential is kept here, and no
/// figure read from the real account (those are read when shown and not stored).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct BoundAccount {
    pub account_id: String,
    pub version: u32,
    pub name: String,
    /// The provider's name (`providers/<name>`).
    pub provider: String,
    /// The provider's own account string; empty for a provider that cannot name the account
    /// (it reads the one logged in).
    pub account: String,
    /// The one currency this QRP account counts in (ISO 4217).
    pub currency: String,
    /// What the provider called the account and its environment when it was bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    /// How far QRP may go with it: 0 code only, 1 read, 2 an order the person presses for,
    /// 3 and 4 the daily orders of an operation (live.md §3, §4).
    pub stage: u8,
    /// The budget QRP allots to this account, in `currency` (a decimal string); none: not allotted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<String>,
    /// Whether a new position may be opened against one of the other side of the same
    /// instrument (両建て). A setting of the account, not of an instrument (the user's
    /// decision, 2026-11-27); written only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hedging: bool,
    /// Whether an AI the person works with at the screen may send this account's currency
    /// orders as the person's second press would (the user's decision, 2026-12-18). Set at
    /// this machine's own screen only; written only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ai_trading: bool,
    /// UTC, RFC 3339: when the person agreed to read this account (once, at the binding).
    pub consent_at: String,
    /// UTC, RFC 3339.
    pub saved_at: String,
}

/// An account saved before providers: moomoo reached through OpenD directly. It is only read.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DirectAccount {
    pub account_id: String,
    pub version: u32,
    pub name: String,
    pub broker: BrokerKind,
    /// moomoo: the OpenD host and port.
    pub host: String,
    pub port: u16,
    /// The broker's account type (moomoo: `JP_TOKUTEI` / `JP_GENERAL`).
    pub account_type: String,
    /// The broker's own account number (moomoo `acc_id`), to pick one when the login has
    /// several real accounts. An account saved without it reads as none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broker_account_id: Option<u64>,
    pub mode: Mode,
    /// The Paper `trading_id`s whose definitions this account runs.
    pub tradings: Vec<String>,
    /// UTC, RFC 3339.
    pub saved_at: String,
}

/// A stored account: bound to a provider's account, or the older direct moomoo form.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Account {
    Bound(BoundAccount),
    Direct(DirectAccount),
}

impl Account {
    pub fn account_id(&self) -> &str {
        match self {
            Account::Bound(a) => &a.account_id,
            Account::Direct(a) => &a.account_id,
        }
    }

    pub fn version(&self) -> u32 {
        match self {
            Account::Bound(a) => a.version,
            Account::Direct(a) => a.version,
        }
    }
}

type StoreResult<T> = std::result::Result<T, StoreError>;

pub struct AccountStore {
    store: VersionStore,
    dir: PathBuf,
}

/// The fields a save sets (the id and version are the store's).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BoundDraft {
    pub name: String,
    pub provider: String,
    pub account: String,
    pub currency: String,
    pub label: Option<String>,
    pub env: Option<String>,
    pub stage: u8,
    pub budget: Option<String>,
    pub hedging: bool,
    pub ai_trading: bool,
    pub consent_at: String,
}

/// The letter the ids of the accounts begin with (`a1`, `a2`, …).
const ACCOUNT_LETTER: char = 'a';
/// The letter of the ids of the accounts kept under the made-up currency pair's place
/// (`qrp_data::FX_SYNTHETIC_PLACE`): an account of the made-up venue is told from an account
/// of the data root by its id alone (`x1` is never `a1`).
pub const MADE_UP_ACCOUNT_LETTER: char = 'x';

impl AccountStore {
    pub fn new(data_root: &Path) -> AccountStore {
        let dir = data_root.join("accounts");
        let made_up = data_root
            .file_name()
            .is_some_and(|name| name == qrp_data::FX_SYNTHETIC_PLACE);
        let letter = if made_up {
            MADE_UP_ACCOUNT_LETTER
        } else {
            ACCOUNT_LETTER
        };
        AccountStore {
            store: VersionStore::new(dir.clone(), letter),
            dir,
        }
    }

    /// Every account at its newest version, by number.
    pub fn list(&self) -> StoreResult<Vec<Account>> {
        let mut out = Vec::new();
        for id in self.store.ids()? {
            if let Some(newest) = self.store.versions(&id)?.into_iter().max() {
                out.push(self.get(&id, newest)?);
            }
        }
        Ok(out)
    }

    pub fn get(&self, account_id: &str, version: u32) -> StoreResult<Account> {
        let account: Account = self.store.read(account_id, version)?;
        if account.account_id() != account_id || account.version() != version {
            return Err(StoreError::Corrupt(format!("{account_id}/{version}.json")));
        }
        Ok(account)
    }

    /// A new bound account when `account_id` is `None`, else its next version.
    pub fn save(
        &self,
        account_id: Option<&str>,
        draft: &BoundDraft,
        saved_at: &str,
    ) -> StoreResult<Account> {
        self.store.append(account_id, |id, version| {
            Account::Bound(BoundAccount {
                account_id: id.to_owned(),
                version,
                name: draft.name.clone(),
                provider: draft.provider.clone(),
                account: draft.account.clone(),
                currency: draft.currency.clone(),
                label: draft.label.clone(),
                env: draft.env.clone(),
                stage: draft.stage,
                budget: draft.budget.clone(),
                hedging: draft.hedging,
                ai_trading: draft.ai_trading,
                consent_at: draft.consent_at.clone(),
                saved_at: saved_at.to_owned(),
            })
        })
    }

    fn orders_path(&self, account_id: &str) -> PathBuf {
        self.dir.join(account_id).join("orders.ndjson")
    }

    /// Appends one line to the account's order record.
    pub fn record_order(&self, account_id: &str, record: &OrderRecord) -> StoreResult<()> {
        if !self.dir.join(account_id).is_dir() {
            return Err(StoreError::NotFound);
        }
        let path = self.orders_path(account_id);
        let io = |e| StoreError::Io(format!("append {}", path.display()), e);
        let mut line = serde_json::to_vec(record)
            .map_err(|e| StoreError::Corrupt(format!("encode order: {e}")))?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(io)?;
        file.write_all(&line).map_err(io)?;
        file.sync_all().map_err(io)
    }

    /// The order record, oldest line first.
    pub fn orders(&self, account_id: &str) -> StoreResult<Vec<OrderRecord>> {
        let path = self.orders_path(account_id);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(StoreError::Io(format!("read {}", path.display()), e)),
        };
        text.lines()
            .map(|line| {
                serde_json::from_str(line)
                    .map_err(|_| StoreError::Corrupt(format!("{account_id}/orders.ndjson")))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(n: i64) -> Decimal {
        Decimal::from(n)
    }

    #[test]
    fn spendable_is_the_strategys_cash_bounded_by_the_account() {
        // A 1M-yen Strategy on a 5M-yen account spends 1M; on a 600k account, 600k.
        assert_eq!(spendable(d(1_000_000), d(5_000_000)), d(1_000_000));
        assert_eq!(spendable(d(1_000_000), d(600_000)), d(600_000));
        assert_eq!(spendable(d(-5), d(100)), d(0));
        assert_eq!(spendable(d(100), d(-5)), d(0));
    }

    #[test]
    fn shortfall_is_what_the_account_cannot_cover() {
        assert_eq!(shortfall(&[d(400), d(300)], d(1000)), d(0));
        assert_eq!(shortfall(&[d(800), d(500)], d(1000)), d(300));
        assert_eq!(shortfall(&[d(1)], d(-1)), d(1));
    }

    #[test]
    fn quantity_follows_the_unit_of_the_broker() {
        let board = Capabilities {
            min_unit: 100,
            odd_lot: false,
        };
        assert_eq!(
            (board.unit(), board.round_down(250), board.round_down(99)),
            (100, 200, 0)
        );
        let odd = Capabilities {
            min_unit: 100,
            odd_lot: true,
        };
        assert_eq!((odd.unit(), odd.round_down(250)), (1, 250));
    }

    fn draft() -> BoundDraft {
        BoundDraft {
            name: "ibkr …4821 JPY".into(),
            provider: "ibkr".into(),
            account: "DU4821".into(),
            currency: "JPY".into(),
            label: Some("paper".into()),
            env: Some("PAPER".into()),
            stage: 1,
            budget: Some("1000000".into()),
            hedging: false,
            ai_trading: false,
            consent_at: "2026-11-21T00:00:00Z".into(),
        }
    }

    #[test]
    fn accounts_append_versions_and_the_newest_is_current() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        assert!(store.list().unwrap().is_empty());
        let first = store.save(None, &draft(), "2026-11-21T00:00:00Z").unwrap();
        assert_eq!((first.account_id(), first.version()), ("a1", 1));
        let second = store
            .save(
                Some("a1"),
                &BoundDraft {
                    budget: Some("1500000".into()),
                    ..draft()
                },
                "2026-11-21T00:00:01Z",
            )
            .unwrap();
        assert_eq!(second.version(), 2);
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        let Account::Bound(newest) = &listed[0] else {
            panic!("bound")
        };
        assert_eq!(newest.budget.as_deref(), Some("1500000"));
        assert!(matches!(
            store.save(Some("a9"), &draft(), "t"),
            Err(StoreError::NotFound)
        ));
        // The first version stays as written.
        let text = std::fs::read_to_string(dir.path().join("accounts/a1/1.json")).unwrap();
        assert!(text.contains("\"budget\": \"1000000\""), "{text}");
    }

    #[test]
    fn the_accounts_under_the_made_up_pairs_place_have_ids_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let place = dir.path().join(qrp_data::FX_SYNTHETIC_PLACE);
        let draft = BoundDraft {
            name: "made up".into(),
            provider: "synth-fx".into(),
            account: "synth-perf".into(),
            currency: "JPY".into(),
            label: None,
            env: Some("PAPER".into()),
            stage: 2,
            budget: None,
            hedging: false,
            ai_trading: false,
            consent_at: "2026-12-19T00:00:00Z".into(),
        };
        let at = "2026-12-19T00:00:00Z";
        let real = AccountStore::new(dir.path())
            .save(None, &draft, at)
            .unwrap();
        let made_up = AccountStore::new(&place).save(None, &draft, at).unwrap();
        assert_eq!((real.account_id(), made_up.account_id()), ("a1", "x1"));
        // Neither store lists the other's.
        assert_eq!(AccountStore::new(dir.path()).list().unwrap(), vec![real]);
        assert_eq!(AccountStore::new(&place).list().unwrap(), vec![made_up]);
    }

    #[test]
    fn an_account_saved_before_providers_is_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("accounts/a1");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            old.join("1.json"),
            r#"{"account_id":"a1","version":1,"name":"moomoo 特定","broker":"MOOMOO","host":"127.0.0.1","port":11111,"account_type":"JP_TOKUTEI","mode":"READ_ONLY","tradings":["t1"],"saved_at":"2026-10-31T00:00:00Z"}"#,
        )
        .unwrap();
        let store = AccountStore::new(dir.path());
        let listed = store.list().unwrap();
        assert!(matches!(&listed[0], Account::Direct(a) if a.port == 11111));
        // A bound account saved next to it gets the next number.
        let next = store.save(None, &draft(), "t").unwrap();
        assert_eq!(next.account_id(), "a2");
    }

    #[test]
    fn orders_are_appended_and_read_back_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        assert!(matches!(
            store.record_order("a1", &record(OrderState::Pending)),
            Err(StoreError::NotFound)
        ));
        store.save(None, &draft(), "t").unwrap();
        assert!(store.orders("a1").unwrap().is_empty());
        store
            .record_order("a1", &record(OrderState::Pending))
            .unwrap();
        store
            .record_order("a1", &record(OrderState::Filled))
            .unwrap();
        let orders = store.orders("a1").unwrap();
        assert_eq!(
            orders.iter().map(|o| o.state).collect::<Vec<_>>(),
            [OrderState::Pending, OrderState::Filled]
        );
    }

    fn record(state: OrderState) -> OrderRecord {
        OrderRecord {
            request: OrderRequest {
                client_id: "a1-2026-10-30-9432".into(),
                instrument: "9432".into(),
                side: Side::Buy,
                shares: 100,
                decision_day: "2026-10-30".into(),
            },
            broker_id: None,
            state,
            filled_shares: 0,
            avg_price: None,
            message: None,
            at: "2026-10-30T07:00:00Z".into(),
        }
    }
}
