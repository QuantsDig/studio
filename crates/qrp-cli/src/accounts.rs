//! Live accounts (docs/spec/live.md): `GET/POST /api/accounts`, `POST /api/accounts/{id}`,
//! `POST /api/accounts/{id}/real` and `POST /api/accounts/{id}/check`. The orders proposed for
//! an account's next open are in `proposals.rs`.
//!
//! A QRP account binds one real account of a provider in one currency and carries the budget
//! QRP allots to it. Binding is the only time the real account is read for the person's
//! consent; the figures read afterwards (`real`) are shown and never stored. `check` is the
//! older direct moomoo read, kept for the accounts saved before providers.

use std::path::Path;

use qrp_engine::Decimal;
use qrp_strategy::live::{Account, AccountStore, BoundAccount, BoundDraft};
use serde_json::{Value, json};

use crate::clock;
use crate::http::Response;
use crate::provider_hub::Hub;

type Answer = Result<Response, Response>;

#[cfg(feature = "direct-read")]
mod direct;

/// How far a QRP account is bound at first: 0 code only, 1 read.
const MAX_STAGE: u8 = 1;
/// How far an account of real money may go (the user's permission 2026-11-27, 「入り口も開けて
/// 下さい」): 2, an order the person presses for each time. The only path that sends at this
/// stage is the currency orders pressed at this machine's screen (fx_orders.rs); the daily
/// orders of an operation need stage 3 and a paper account as before.
const MAX_REAL_STAGE: u8 = 2;
/// How far an account the provider declared a paper account may go (live.md §1, §3): 2 one
/// order approved by hand, 3 each day's orders sent after a look, 4 sent without one.
/// An account of real money stops at [`MAX_REAL_STAGE`].
const MAX_PAPER_STAGE: u8 = 4;

pub fn route(
    data_root: &Path,
    hub: &Hub,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answer> {
    Some(match (method, segments) {
        ("GET", []) => list(data_root),
        ("POST", []) => bind(data_root, hub, body),
        ("POST", [id]) => update(data_root, hub, id, body),
        ("POST", [id, "real"]) => real(data_root, hub, id),
        ("POST", [id, "check"]) => check(data_root, id, body),
        ("GET", [id, "proposals"]) => crate::proposals::get(data_root, id),
        ("POST", [id, "proposals", "send"]) => {
            crate::proposals::send(data_root, hub, id, body, clock::now_secs())
        }
        ("POST", [id, "proposals", "settle"]) => {
            crate::proposals::settle(data_root, hub, id, clock::now_secs())
        }
        ("POST", [id, "proposals", "choice"]) => {
            crate::proposals::choose(data_root, id, body, &clock::now_utc())
        }
        _ => return None,
    })
}

/// The writes and the connection to a real account ask `human_confirmed: true`, as the other
/// write APIs do.
fn confirmed(body: &Value) -> Result<(), Response> {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    Ok(())
}

fn bad(code: &str, message: &str) -> Response {
    Response::error(400, code, message)
}

fn store_error(error: qrp_strategy::StoreError) -> Response {
    match error {
        qrp_strategy::StoreError::NotFound => {
            Response::error(404, "ACCOUNT_NOT_FOUND", "no such account")
        }
        other => Response::error(500, "ACCOUNT_STORE_UNAVAILABLE", &other.to_string()),
    }
}

fn list(data_root: &Path) -> Answer {
    let accounts = AccountStore::new(data_root).list().map_err(store_error)?;
    Ok(Response::json(200, &json!({ "accounts": accounts })))
}

fn find(data_root: &Path, id: &str) -> Result<Account, Response> {
    AccountStore::new(data_root)
        .list()
        .map_err(store_error)?
        .into_iter()
        .find(|a| a.account_id() == id)
        .ok_or_else(|| Response::error(404, "ACCOUNT_NOT_FOUND", "no such account"))
}

pub(crate) fn bound(data_root: &Path, id: &str) -> Result<BoundAccount, Response> {
    match find(data_root, id)? {
        Account::Bound(a) => Ok(a),
        Account::Direct(_) => Err(Response::error(
            409,
            "ACCOUNT_NOT_BOUND",
            "この口座はプロバイダーに紐づいていない旧形式です",
        )),
    }
}

fn name_of(body: &Value) -> Result<String, Response> {
    let name = body["name"].as_str().map(str::trim).unwrap_or("");
    if name.is_empty() || name.chars().count() > 80 {
        return Err(bad("INVALID_ACCOUNT", "name must be 1..=80 characters"));
    }
    Ok(name.to_owned())
}

fn stage_of(value: &Value, env: Option<&str>) -> Result<u8, Response> {
    let most = match env {
        Some("PAPER") => MAX_PAPER_STAGE,
        Some("REAL") => MAX_REAL_STAGE,
        _ => MAX_STAGE,
    };
    value
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| *n <= most)
        .ok_or_else(|| {
            bad(
                "STAGE_NOT_SUPPORTED",
                "stage は 0(コードのみ)か 1(読み取り)です。2(1回ずつ手で押す注文)は実際のお金の口座とペーパーの口座に、3・4 はプロバイダーがペーパーと宣言した口座だけに付けられます",
            )
        })
}

/// The budget as a non-negative decimal in the account's currency; `null` is "not allotted".
fn budget_of(value: &Value) -> Result<Option<String>, Response> {
    let invalid = || bad("INVALID_BUDGET", "budget must be a non-negative decimal");
    let text = match value {
        Value::Null => return Ok(None),
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return Err(invalid()),
    };
    let amount: Decimal = text.parse().map_err(|_| invalid())?;
    if amount.is_sign_negative() {
        return Err(invalid());
    }
    Ok(Some(amount.normalize().to_string()))
}

/// `POST /api/accounts`: binds one real account (as the provider lists it) in one currency and
/// allots the QRP budget. The agreement to read the account is this call (`human_confirmed`).
fn bind(data_root: &Path, hub: &Hub, body: &Value) -> Answer {
    confirmed(body)?;
    let name = name_of(body)?;
    let provider = body["provider"]
        .as_str()
        .filter(|p| !p.is_empty())
        .ok_or_else(|| bad("INVALID_ACCOUNT", "provider is required"))?;
    let account = body["account"].as_str().unwrap_or("");
    let currency = body["currency"]
        .as_str()
        .filter(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()))
        .ok_or_else(|| bad("INVALID_ACCOUNT", "currency must be an ISO 4217 code"))?;
    let budget = budget_of(body.get("budget").unwrap_or(&Value::Null))?;
    // The pair must be one the provider itself lists (nothing typed in by hand).
    let (label, env) = match hub.listing(provider)? {
        None if account.is_empty() => (None, None),
        None => {
            return Err(bad(
                "ACCOUNT_NOT_LISTED",
                "このプロバイダーは口座の一覧を返しません。口座は指定せずに登録してください",
            ));
        }
        Some((rows, _)) => {
            let row = rows
                .iter()
                .find(|r| r["account"].as_str().unwrap_or("") == account)
                .ok_or_else(|| {
                    bad(
                        "ACCOUNT_NOT_LISTED",
                        "その口座はプロバイダーの一覧にありません",
                    )
                })?;
            if let Some(currencies) = row["currencies"].as_array().filter(|c| !c.is_empty())
                && !currencies.iter().any(|c| c.as_str() == Some(currency))
            {
                return Err(bad(
                    "CURRENCY_NOT_LISTED",
                    "その通貨は、この口座がプロバイダーの一覧に挙げた通貨にありません",
                ));
            }
            (
                row["label"].as_str().map(str::to_owned),
                row["env"].as_str().map(str::to_owned),
            )
        }
    };
    let stage = match body.get("stage") {
        None => MAX_STAGE,
        Some(v) => stage_of(v, env.as_deref())?,
    };
    let store = AccountStore::new(data_root);
    let same = store.list().map_err(store_error)?.into_iter().find(|a| {
        matches!(a, Account::Bound(b)
            if b.provider == provider && b.account == account && b.currency == currency)
    });
    if let Some(existing) = same {
        return Ok(Response::json(
            409,
            &json!({"error": {"code": "ACCOUNT_ALREADY_BOUND",
                "message": "この実口座・通貨はすでに別の QuantsDig の口座に紐づいています",
                "details": {"account_id": existing.account_id()}}}),
        ));
    }
    let now = clock::now_utc();
    let draft = BoundDraft {
        name,
        provider: provider.to_owned(),
        account: account.to_owned(),
        currency: currency.to_owned(),
        label,
        env,
        stage,
        budget,
        hedging: false,
        ai_trading: false,
        consent_at: now.clone(),
    };
    let saved = store.save(None, &draft, &now).map_err(store_error)?;
    hub.restage(provider);
    Ok(Response::json(200, &json!({ "account": saved })))
}

/// `POST /api/accounts/{id}`: the next version with a new name, stage or budget. What the
/// account is bound to (provider, real account, currency) is never changed: a new QRP account
/// is made for another one, and the old one stays.
fn update(data_root: &Path, hub: &Hub, id: &str, body: &Value) -> Answer {
    confirmed(body)?;
    let current = bound(data_root, id)?;
    for key in ["provider", "account", "currency"] {
        if body.get(key).is_some() {
            return Err(bad(
                "BINDING_IMMUTABLE",
                "紐づけ(プロバイダー・実口座・通貨)は変えられません。新しい口座を作ってください",
            ));
        }
    }
    let mut draft = BoundDraft {
        name: current.name.clone(),
        provider: current.provider.clone(),
        account: current.account.clone(),
        currency: current.currency.clone(),
        label: current.label.clone(),
        env: current.env.clone(),
        stage: current.stage,
        budget: current.budget.clone(),
        hedging: current.hedging,
        ai_trading: current.ai_trading,
        consent_at: current.consent_at.clone(),
    };
    if body.get("name").is_some() {
        draft.name = name_of(body)?;
    }
    if let Some(v) = body.get("stage") {
        draft.stage = stage_of(v, current.env.as_deref())?;
    }
    if let Some(v) = body.get("budget") {
        draft.budget = budget_of(v)?;
    }
    if let Some(v) = body.get("hedging") {
        draft.hedging = v.as_bool().ok_or_else(|| {
            bad(
                "INVALID_ACCOUNT",
                "hedging は true か false です（両建てをするか）",
            )
        })?;
    }
    if let Some(v) = body.get("ai_trading") {
        // Whether an AI may send orders is a person's own word: `human_confirmed` below.
        draft.ai_trading = v.as_bool().ok_or_else(|| {
            bad(
                "INVALID_ACCOUNT",
                "ai_trading は true か false です（AI の売買を許すか）",
            )
        })?;
    }
    let same = draft.name == current.name
        && draft.stage == current.stage
        && draft.budget == current.budget
        && draft.hedging == current.hedging
        && draft.ai_trading == current.ai_trading;
    if same {
        return Ok(Response::json(
            200,
            &json!({ "account": Account::Bound(current) }),
        ));
    }
    let saved = AccountStore::new(data_root)
        .save(Some(id), &draft, &clock::now_utc())
        .map_err(store_error)?;
    hub.restage(&current.provider);
    Ok(Response::json(200, &json!({ "account": saved })))
}

/// `POST /api/accounts/{id}/real`: the real account's balance and positions, read now through
/// the provider (same answer as `/api/providers/{name}/read`). Stored nowhere. The agreement
/// was given when the account was bound; a stage-0 account is not read.
fn real(data_root: &Path, hub: &Hub, id: &str) -> Answer {
    let account = bound(data_root, id)?;
    if account.stage < 1 {
        return Err(Response::error(
            409,
            "ACCOUNT_STAGE_ZERO",
            "段階0の口座は実口座を読みません",
        ));
    }
    let mut body = json!({"human_confirmed": true, "currency": account.currency});
    if !account.account.is_empty() {
        body["account"] = json!(account.account);
    }
    hub.read(&account.provider, &body)
}

#[cfg(feature = "direct-read")]
fn direct_read(account: &qrp_strategy::live::DirectAccount) -> Result<direct::Read, Response> {
    direct::MoomooBroker {
        host: account.host.clone(),
        port: account.port,
        acc_id: account.broker_account_id,
    }
    .read()
    .map_err(|e| Response::error(502, e.code, &e.message))
}

/// A build without the direct read (a dist for other people): the account stays listed and
/// is not read.
#[cfg(not(feature = "direct-read"))]
fn direct_read(_: &qrp_strategy::live::DirectAccount) -> Result<Unread, Response> {
    Err(Response::error(
        409,
        "ACCOUNT_DIRECT_NOT_BUILT",
        "この版には、旧形式の口座を読む機能が入っていません。プロバイダーに紐づけた口座を作って読みます",
    ))
}

/// What a build without the direct read never has.
#[cfg(not(feature = "direct-read"))]
struct Unread {
    power: qrp_engine::Decimal,
    cash: Option<qrp_engine::Decimal>,
    holdings: Vec<qrp_strategy::live::BrokerHolding>,
}

/// `POST /api/accounts/{id}/check`: the older direct moomoo read of the buying power and the
/// holdings. Places nothing.
fn check(data_root: &Path, account_id: &str, body: &Value) -> Answer {
    confirmed(body)?;
    let Account::Direct(account) = find(data_root, account_id)? else {
        return Err(Response::error(
            409,
            "ACCOUNT_NOT_DIRECT",
            "プロバイダーに紐づけた口座は /real で読みます",
        ));
    };
    let read = direct_read(&account)?;
    Ok(Response::json(
        200,
        &json!({
            "account_id": account.account_id,
            "buying_power": read.power.to_string(),
            "cash": read.cash.map(|c| c.to_string()),
            "holdings": read.holdings,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_is_a_non_negative_decimal_or_not_allotted() {
        assert_eq!(
            budget_of(&json!("1000000")).ok().unwrap().as_deref(),
            Some("1000000")
        );
        assert_eq!(
            budget_of(&json!(250.50)).ok().unwrap().as_deref(),
            Some("250.5")
        );
        assert_eq!(budget_of(&Value::Null).ok().unwrap(), None);
        assert!(budget_of(&json!("-1")).is_err());
        assert!(budget_of(&json!("abc")).is_err());
        assert!(budget_of(&json!(true)).is_err());
    }

    #[test]
    fn the_ordering_stages_exist_only_for_an_account_declared_paper() {
        for env in [None, Some("REAL"), Some("UNKNOWN"), Some("SIMULATED")] {
            assert_eq!(stage_of(&json!(0), env).ok().unwrap(), 0);
            assert_eq!(stage_of(&json!(1), env).ok().unwrap(), 1);
            // Real money: an order pressed for by hand each time (2), and no further.
            assert_eq!(
                stage_of(&json!(2), env).is_ok(),
                env == Some("REAL"),
                "{env:?}"
            );
            assert!(stage_of(&json!(3), env).is_err(), "{env:?}");
            assert!(stage_of(&json!("1"), env).is_err());
        }
        for stage in 0..=4 {
            assert_eq!(stage_of(&json!(stage), Some("PAPER")).ok().unwrap(), stage);
        }
        assert!(stage_of(&json!(5), Some("PAPER")).is_err());
    }
}
