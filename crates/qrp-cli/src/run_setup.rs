//! What a run created from a request body needs besides its Strategy and its days: the
//! parameters, initial cash, costs, provider and Settings (shared by the Paper, the
//! practice and the operations; kept apart so that removing one does not take the others').

use std::path::Path;

use qrp_dsl::ParamValue;
use qrp_engine::{Costs, Decimal};
use qrp_strategy::providers::Provider;
use serde_json::{Map, Value};

use crate::features;
use crate::http::Response;

fn bad(code: &str, message: &str) -> Response {
    Response::error(400, code, message)
}

/// What a run created from a request body needs besides its Strategy and its days (shared
/// by the Paper, the practice and the operations).
pub(crate) struct RunSetup {
    pub parameters: Map<String, Value>,
    pub values: Vec<(String, ParamValue)>,
    pub initial_cash: Decimal,
    pub costs: Costs,
    pub provider: Provider,
    /// The Settings the record keeps (the fixed budget).
    pub saved_settings: qrp_dsl::Settings,
    /// The Settings the run qualifies under.
    pub settings: qrp_dsl::Settings,
    pub withholding_tax: bool,
    pub budget_follows_cash: bool,
    /// The most instruments the run holds at once; none for no limit.
    pub max_positions: Option<u32>,
    /// The most one instrument may cost (円); none for no limit. Only an operation keeps it:
    /// the Paper and the practice refuse one ([`refuse_position_budget`]).
    pub position_budget: Option<u64>,
}

/// The Paper and the practice do not keep a spend per instrument (their saved form has no
/// use of it yet); a request that gives one is refused, not ignored.
pub(crate) fn refuse_position_budget(setup: &RunSetup) -> Result<(), Response> {
    if setup.position_budget.is_some() {
        return Err(bad(
            "POSITION_BUDGET_NOT_SUPPORTED",
            "1銘柄あたりの予算（position_budget）は、試算・QQL の流し方・運用で使えます（練習・Paper には保存できません）",
        ));
    }
    Ok(())
}

/// The parameters, initial cash, costs, provider and Settings of a request body (it
/// names `target_gross_budget_jpy`, `minimum_purchasable_lots` and `budget_follows_cash`); `invalid` is the code of a bad field.
/// 400 `RUN_CONDITIONS_REQUIRED` when the body leaves one of the three (or `max_positions`) out.
pub(crate) fn run_setup(
    data_root: &Path,
    body: &Value,
    invalid: &str,
) -> Result<RunSetup, Response> {
    let parameters: Map<String, Value> = match &body["parameters"] {
        Value::Null => Map::new(),
        Value::Object(map) => map.clone(),
        _ => return Err(bad("INVALID_PARAMETERS", "parameters はobjectです")),
    };
    let values = qrp_strategy::parameter_values(&parameters)
        .ok_or_else(|| bad("INVALID_PARAMETERS", "parameterの値は数値または真偽値です"))?;
    let initial_cash = match &body["initial_cash"] {
        Value::String(text) => text.trim().parse::<Decimal>().ok(),
        Value::Number(n) => n.to_string().parse::<Decimal>().ok(),
        _ => None,
    }
    .ok_or_else(|| bad(invalid, "初期資金は数値で指定します"))?;
    let number = |name: &str, label: &str| {
        body[name]
            .as_f64()
            .ok_or_else(|| bad(invalid, &format!("{label}は数値で指定します")))
    };
    let withholding_tax = features::withholding_tax(data_root)?;
    let provider = features::provider(body)?;
    // Only `RATE` takes the commission rate; the others charge their broker's table.
    let costs = Costs {
        commission_rate: if provider == Provider::Rate {
            number("commission_rate", "手数料率")?
        } else {
            0.0
        },
        slippage_bps: number("slippage_bps", "slippage")?,
        withholding_tax,
    };
    let features::RunConditions {
        saved: saved_settings,
        run: settings,
        budget_follows_cash,
        max_positions,
        position_budget,
    } = features::run_conditions(data_root, body, invalid)?;
    Ok(RunSetup {
        parameters,
        values,
        initial_cash,
        costs,
        provider,
        saved_settings,
        settings,
        withholding_tax,
        budget_follows_cash,
        max_positions,
        position_budget,
    })
}

/// The rules of the run's account of a request body (quantity-engine.md §4.1a): `account_spec`,
/// an object of the rules that are not the default ones (`{"proceeds": "same_morning"}`);
/// absent or `null` for the default account. A rule it does not know is refused, not ignored.
pub(crate) fn account_spec(
    body: &Value,
    invalid: &str,
) -> Result<Option<qrp_strategy::AccountRecord>, Response> {
    match &body["account_spec"] {
        Value::Null => Ok(None),
        Value::Object(given) => {
            // What the request chooses, apart from the terms: whether margin is used, and
            // whether the run trades leveraged or inverse ETFs (the rate of those).
            let mut terms = given.clone();
            let mut choice = |key: &str| match terms.remove(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Bool(chosen)) => Ok(Some(chosen)),
                Some(_) => Err(bad(
                    invalid,
                    &format!("account_spec.{key} は true か false です"),
                )),
            };
            let margin = choice("margin")?;
            let leveraged = choice("leveraged_products")?.unwrap_or(false);
            // The rules the Service read from the spec of the provider `from` names
            // ([`with_declared_rules`]); a request cannot write them.
            let declared: Option<qrp_strategy::providers::AccountRules> = terms
                .remove(declared_key())
                .and_then(|rules| serde_json::from_value(rules).ok());
            let mut account: qrp_strategy::AccountRecord = serde_json::from_value(Value::Object(terms))
                .map_err(|_| {
                    bad(
                        invalid,
                        "account_spec は {\"proceeds\": \"next_decision\"（売りの代金は次の判断から使う。既定）か \"same_morning\"（同じ朝の買いに使う）}、または信用の買い建て {\"kind\": \"margin\", \"interest_rate\": 年率, \"margin_rate\"・\"min_margin_jpy\"・\"maintenance_rate\"・\"term_months\"（省くと 0.30・300000・0.20・6）} です",
                    )
                })?;
            if account.as_of.is_some() {
                return Err(bad(
                    invalid,
                    "account_spec.as_of は書けません（取った決まりの日付を記録する項目です）",
                ));
            }
            match margin {
                Some(true) => account.kind = qrp_strategy::FundingKind::Margin,
                Some(false) if account.kind == qrp_strategy::FundingKind::Margin => {
                    return Err(bad(
                        invalid,
                        "account_spec の margin: false と kind: \"margin\" は一緒に書けません",
                    ));
                }
                _ => {}
            }
            // The declared rules the terms not given are taken from: those of `from`, or of
            // the run's provider when the request chooses by `margin` alone.
            let source = account.from.clone().or_else(|| {
                margin
                    .and_then(|_| body["provider"].as_str())
                    .map(str::to_owned)
            });
            let rules = match &source {
                None => None,
                Some(id) => match qrp_strategy::providers::Provider::from_id(id) {
                    Some(provider) => provider.account_rules(),
                    None if account.from.is_some() => match declared {
                        Some(rules) => Some(rules),
                        None => {
                            return Err(bad(
                                invalid,
                                "account_spec.from は取引先の ID（RATE・TACHIBANA・IB_FIXED・MOOMOO・KABU_SOR・KABU_NO_SOR）か、承認済みのプロバイダーの名前です",
                            ));
                        }
                    },
                    None => None,
                },
            };
            let account =
                account.resolved(rules.as_ref(), source.as_deref().unwrap_or(""), leveraged);
            // Its own code, whatever door was asked: the screen asks for the rate on it.
            if account.kind == qrp_strategy::FundingKind::Margin && account.interest_rate.is_none()
            {
                return Err(bad(
                    "MARGIN_INTEREST_REQUIRED",
                    if source.is_some() {
                        "この取引先は信用の金利を宣言していません。account_spec.interest_rate（年率。例: 0.028）を書いてください"
                    } else {
                        "kind: \"margin\" には interest_rate（買い建ての金利。年率。例: 0.028）が要ります"
                    },
                ));
            }
            account.check().map_err(|why| bad(invalid, why))?;
            Ok(Some(account))
        }
        _ => Err(bad(invalid, "account_spec はobjectです")),
    }
}

/// The key the declared rules of a provider travel under inside `account_spec`, between
/// [`with_declared_rules`] and [`account_spec`]. It differs in every process, so a request
/// cannot name it: what a run records as taken from a provider was read from its spec.
fn declared_key() -> &'static str {
    use std::hash::{BuildHasher, Hasher};
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        let nonce = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        format!("declared#{nonce:016x}")
    })
}

/// The request body with the account rules its `account_spec.from` refers to, when `from`
/// names a provider instead of a broker of the built-in table (quantity-engine.md §4.1c):
/// `declared` answers the rules an approved provider declares in its spec (`account_rules`,
/// provider.md §3.5), `None` for a name that is no provider, and why not for one whose rules
/// cannot be read. Nothing is asked of the provider here: the spec is the one already held.
pub(crate) fn with_declared_rules(
    mut body: Value,
    invalid: &str,
    declared: impl FnOnce(&str) -> Option<Result<qrp_strategy::providers::AccountRules, String>>,
) -> Result<Value, Response> {
    let Some(from) = body["account_spec"]["from"].as_str().map(str::to_owned) else {
        return Ok(body);
    };
    if qrp_strategy::providers::Provider::from_id(&from).is_some() {
        return Ok(body);
    }
    match declared(&from) {
        None => {}
        Some(Err(why)) => return Err(bad(invalid, &why)),
        Some(Ok(rules)) => {
            let rules = serde_json::to_value(rules).unwrap_or(Value::Null);
            if let Some(spec) = body["account_spec"].as_object_mut() {
                spec.insert(declared_key().to_owned(), rules);
            }
        }
    }
    Ok(body)
}

/// The practice and the operations trade in the default account only (an operation bound to
/// a broker's account is not sized on cash the broker may not count); a request that gives
/// another rule is refused, not ignored.
pub(crate) fn refuse_account_spec(body: &Value, invalid: &str) -> Result<(), Response> {
    match account_spec(body, invalid)? {
        Some(account) if account != qrp_strategy::AccountRecord::default() => Err(bad(
            "ACCOUNT_SPEC_NOT_SUPPORTED",
            "口座の仕様（account_spec）は、試算と Paper で使えます（練習・運用には保存できません）",
        )),
        _ => Ok(()),
    }
}

/// The run's own holding rule of a request body (quantity-engine.md §4.9): `add_buy`
/// (`"forbid"`, `"merge"` or `"lots"`) and `reserve_ratio` (a number in [0, 1)), each absent or `null` for
/// none. With neither the run keeps the legacy rule and its results.
pub(crate) fn holding_rule(
    body: &Value,
    invalid: &str,
) -> Result<(Option<qrp_strategy::AddBuyRule>, Option<f64>), Response> {
    let add_buy = match &body["add_buy"] {
        Value::Null => None,
        Value::String(s) if s == "forbid" => Some(qrp_strategy::AddBuyRule::Forbid),
        Value::String(s) if s == "merge" => Some(qrp_strategy::AddBuyRule::Merge),
        Value::String(s) if s == "lots" => Some(qrp_strategy::AddBuyRule::Lots),
        _ => {
            return Err(bad(
                invalid,
                "add_buy は \"forbid\"（保有中は買わない）、\"merge\"（買い増し）、\"lots\"（別ロットで買い増し）です",
            ));
        }
    };
    let reserve_ratio = match &body["reserve_ratio"] {
        Value::Null => None,
        Value::Number(n) => match n.as_f64() {
            Some(r) if r.is_finite() && (0.0..1.0).contains(&r) => Some(r),
            _ => {
                return Err(bad(
                    invalid,
                    "reserve_ratio は0以上1未満の数です（新しい銘柄の最初の買いで残す現金の割合）",
                ));
            }
        },
        _ => return Err(bad(invalid, "reserve_ratio は数値です")),
    };
    Ok((add_buy, reserve_ratio))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_position_budget_of_a_body() {
        let read = |body: Value| features::position_budget(&body, "X").ok();
        // Absent or null is none; a whole number of yen, at least 1, is the budget.
        assert_eq!(read(json!({})), Some(None));
        assert_eq!(read(json!({"position_budget": null})), Some(None));
        assert_eq!(
            read(json!({"position_budget": 500000})),
            Some(Some(500_000))
        );
        for bad in [json!(0), json!(-1), json!(1.5), json!("1000"), json!(true)] {
            assert_eq!(read(json!({ "position_budget": bad })), None, "{bad}");
        }
    }

    /// The terms a request does not give are those the provider's rules declare
    /// (quantity-engine.md §4.1c).
    /// `from` may name a provider: the Service puts the rules of its spec beside the
    /// request, and the run records the provider and the day of its rules. A request cannot
    /// write such rules itself.
    #[test]
    fn the_margin_terms_are_taken_from_a_providers_spec() {
        let rules: qrp_strategy::providers::AccountRules = serde_json::from_value(json!(
            {"margin": {"margin_rate": 0.31, "interest_rate": 0.025}, "as_of": "2026-12-01"}
        ))
        .unwrap();
        let body = json!({"provider": "RATE", "account_spec": {"from": "fake", "margin": true}});
        let declared = with_declared_rules(body.clone(), "X", |name| {
            assert_eq!(name, "fake");
            Some(Ok(rules.clone()))
        })
        .ok()
        .unwrap();
        let account = account_spec(&declared, "X")
            .ok()
            .flatten()
            .expect("declared");
        assert_eq!(account.margin_terms(), Some((0.31, 300_000, 0.2, 0.025, 6)));
        assert_eq!(
            (account.from.as_deref(), account.as_of.as_deref()),
            (Some("fake"), Some("2026-12-01"))
        );
        // What is saved holds the terms, not the rules they were taken from.
        let saved = serde_json::to_value(&account).unwrap();
        assert!(
            saved
                .as_object()
                .unwrap()
                .keys()
                .all(|key| !key.starts_with("declared"))
        );
        // A provider that declares nothing: the request gives the interest rate.
        let empty = with_declared_rules(
            json!({"account_spec": {"from": "fake", "margin": true, "interest_rate": 0.03}}),
            "X",
            |_| Some(Ok(Default::default())),
        )
        .ok()
        .unwrap();
        let written = account_spec(&empty, "X").ok().flatten().expect("written");
        assert_eq!(written.margin_terms(), Some((0.3, 300_000, 0.2, 0.03, 6)));
        // No such provider, one whose rules cannot be read, and rules written by the request.
        let unknown = with_declared_rules(body.clone(), "X", |_| None)
            .ok()
            .unwrap();
        assert!(account_spec(&unknown, "X").is_err());
        assert!(with_declared_rules(body.clone(), "X", |_| Some(Err("no".into()))).is_err());
        assert!(
            account_spec(&body, "X").is_err(),
            "not passed through the Service's door"
        );
        let forged = json!({"account_spec": {"from": "fake", "margin": true,
            "declared": {"margin": {"interest_rate": 0.0}}}});
        assert!(account_spec(&forged, "X").is_err());
        // A broker of the built-in table is not asked of the providers.
        let builtin = json!({"account_spec": {"from": "KABU_SOR", "margin": true}});
        assert_eq!(
            with_declared_rules(builtin.clone(), "X", |_| panic!("not asked")).ok(),
            Some(builtin)
        );
    }

    #[test]
    fn the_margin_terms_are_taken_from_the_declared_rules() {
        let read = |body: Value| account_spec(&body, "X").ok().flatten();
        // The run's provider declares them: the request only says that margin is used.
        let kabu = read(json!({"provider": "KABU_SOR", "account_spec": {"margin": true}}))
            .expect("declared");
        assert_eq!(kabu.margin_terms(), Some((0.3, 300_000, 0.2, 0.028, 6)));
        assert_eq!(
            (
                kabu.from.as_deref(),
                kabu.as_of.as_deref(),
                kabu.max_leverage
            ),
            (Some("KABU_SOR"), Some("2026-12-13"), None)
        );
        // Leveraged ETFs take their rate, and the holder's own limit is kept.
        let leveraged = read(json!({"provider": "KABU_SOR", "account_spec":
            {"margin": true, "leveraged_products": true, "max_leverage": 2.0}}))
        .expect("declared");
        assert_eq!(leveraged.margin_rate, Some(0.6));
        assert_eq!(leveraged.max_leverage, Some(2.0));
        // A term the request gives stays; `from` names the rules whatever the provider.
        let own = read(json!({"provider": "RATE", "account_spec":
            {"from": "KABU_NO_SOR", "kind": "margin", "interest_rate": 0.03}}))
        .expect("declared");
        assert_eq!(own.margin_terms(), Some((0.3, 300_000, 0.2, 0.03, 6)));
        assert_eq!(own.from.as_deref(), Some("KABU_NO_SOR"));
        // A provider that declares nothing: the request gives the interest rate, and
        // nothing is recorded as taken.
        let written = read(json!({"provider": "TACHIBANA", "account_spec":
            {"margin": true, "interest_rate": 0.0294}}))
        .expect("written");
        assert_eq!(written.margin_terms(), Some((0.3, 300_000, 0.2, 0.0294, 6)));
        assert_eq!((written.from, written.as_of), (None, None));
        // Margin not used is the default account.
        assert_eq!(
            read(json!({"provider": "KABU_SOR", "account_spec": {"margin": false}})),
            Some(qrp_strategy::AccountRecord::default())
        );
        // No interest rate from the request or the rules: its own code.
        for lacking in [
            json!({"provider": "TACHIBANA", "account_spec": {"margin": true}}),
            json!({"account_spec": {"kind": "margin"}}),
        ] {
            let refused = account_spec(&lacking, "X").expect_err("refused");
            assert_eq!(refused.status, 400);
            assert!(
                String::from_utf8_lossy(&refused.body).contains("MARGIN_INTEREST_REQUIRED"),
                "{lacking}"
            );
        }
        for bad in [
            json!({"provider": "TACHIBANA", "account_spec": {"margin": true}}),
            json!({"account_spec": {"margin": true}}),
            json!({"account_spec": {"margin": "yes"}}),
            json!({"account_spec": {"margin": false, "kind": "margin", "interest_rate": 0.03}}),
            json!({"account_spec": {"from": "NOPE", "margin": true}}),
            json!({"provider": "KABU_SOR", "account_spec": {"margin": true, "as_of": "2026-01-01"}}),
            json!({"provider": "KABU_SOR", "account_spec": {"margin": true, "max_leverage": 0}}),
            json!({"provider": "KABU_SOR", "account_spec": {"max_leverage": 2.0}}),
        ] {
            assert!(account_spec(&bad, "X").is_err(), "{bad}");
        }
    }

    #[test]
    fn the_account_of_a_body() {
        use qrp_strategy::{AccountRecord, ProceedsRule};
        assert_eq!(account_spec(&json!({}), "X").ok(), Some(None));
        assert_eq!(
            account_spec(&json!({"account_spec": null}), "X").ok(),
            Some(None)
        );
        assert_eq!(
            account_spec(&json!({"account_spec": {}}), "X").ok(),
            Some(Some(AccountRecord::default()))
        );
        assert_eq!(
            account_spec(&json!({"account_spec": {"proceeds": "same_morning"}}), "X").ok(),
            Some(Some(AccountRecord {
                proceeds: ProceedsRule::SameMorning,
                ..AccountRecord::default()
            }))
        );
        for bad in [
            json!({"account_spec": "same_morning"}),
            json!({"account_spec": {"proceeds": "at_once"}}),
            // A margin account says its interest rate, keeps its terms in range, and is
            // sized at D from its room as it stands.
            json!({"account_spec": {"kind": "margin"}}),
            json!({"account_spec": {"kind": "margin", "interest_rate": 0.028, "margin_rate": 0.0}}),
            json!({"account_spec": {"kind": "margin", "interest_rate": 0.028, "maintenance_rate": 0.5}}),
            json!({"account_spec": {"kind": "margin", "interest_rate": 0.028, "proceeds": "same_morning"}}),
            json!({"account_spec": {"margin_rate": 0.6}}),
            json!({"account_spec": {"kind": "short", "interest_rate": 0.028}}),
        ] {
            assert!(account_spec(&bad, "X").is_err(), "{bad}");
        }
        let margin = account_spec(
            &json!({"account_spec": {"kind": "margin", "interest_rate": 0.028, "margin_rate": 0.6}}),
            "X",
        )
        .ok()
        .flatten()
        .expect("a margin account");
        assert_eq!(margin.margin_terms(), Some((0.6, 300_000, 0.2, 0.028, 6)));
        assert!(
            refuse_account_spec(
                &json!({"account_spec": {"kind": "margin", "interest_rate": 0.028}}),
                "X"
            )
            .is_err()
        );
        assert!(
            refuse_account_spec(&json!({"account_spec": {"proceeds": "next_decision"}}), "X")
                .is_ok()
        );
        assert!(
            refuse_account_spec(&json!({"account_spec": {"proceeds": "same_morning"}}), "X")
                .is_err()
        );
    }

    #[test]
    fn the_holding_rule_of_a_body() {
        assert_eq!(holding_rule(&json!({}), "X").ok(), Some((None, None)));
        let (add_buy, reserve) =
            holding_rule(&json!({"add_buy": "forbid", "reserve_ratio": 0.25}), "X")
                .ok()
                .unwrap();
        assert_eq!(add_buy, Some(qrp_strategy::AddBuyRule::Forbid));
        assert_eq!(reserve, Some(0.25));
        for bad in [
            json!({"add_buy": "average"}),
            json!({"add_buy": 1}),
            json!({"reserve_ratio": 1.0}),
            json!({"reserve_ratio": -0.1}),
            json!({"reserve_ratio": "0.3"}),
        ] {
            assert!(holding_rule(&bad, "X").is_err(), "{bad}");
        }
    }
}
