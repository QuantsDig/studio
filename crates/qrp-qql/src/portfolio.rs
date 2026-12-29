//! `portfolio` (docs/spec/qql.md §2.7): a Strategy run as an account over windows of a
//! period, its variants the axes of `vary`, as Previews whose roles are evaluated once
//! ([`qrp_strategy::preview_window_sets`]). The result is the distribution of the windows'
//! returns per run, the groups of runs (averaged over axes, divided by the windows, against
//! a baseline), the benchmarks over the same windows, one row per window and, with
//! `compare`, where the first run and each other first part in each window.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use qrp_data::{Date, View};
use qrp_dsl::{NO_BUDGET_CAP, ParamValue, Restriction, Settings};
use qrp_engine::{AddBuy, Allocation, Costs, Decimal};
use qrp_strategy::providers::Provider;
use qrp_strategy::{
    Definition, FillRow, Holding, PreviewArea, PreviewRequest, PreviewWindow, Summary,
    WindowRecords, WindowSet, WindowValues, preview_window_sets,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::benchmark::{self, Benchmark};
use crate::multiple_testing;
use crate::query::{day, hex};
use crate::run::calendar_sessions;

/// The fields of a `portfolio` query. `source` is written by the canonical form: the saved
/// version a resolved definition came from.
const FIELDS: [&str; 19] = [
    "kind",
    "strategy",
    "source",
    "parameters",
    "period",
    "windows",
    "initial_cash",
    "settings",
    "commission_rate",
    "provider",
    "slippage_bps",
    "compare",
    "deflate",
    "withholding_tax",
    "split",
    "vary",
    "average",
    "baseline",
    "by",
];

/// The fields of a `patches` axis's patch. `script` replaces the whole script; `set`
/// (`{variable: expression}`), `entry_drop` / `exit_drop` (the names or texts of arguments)
/// and `entry_add` / `exit_add` (conditions) edit it; `exit_held_drop` / `exit_held_add` do the
/// same to `exit_held(…)` (docs/spec/qql.md §2.7).
const PATCH_FIELDS: [&str; 18] = [
    "script",
    "set",
    "entry_drop",
    "entry_add",
    "exit_drop",
    "exit_add",
    "exit_held_drop",
    "exit_held_add",
    "exit1_ratio",
    "max_positions",
    "position_budget",
    "minimum_purchasable_lots",
    "parameters",
    "initial_cash",
    "settings",
    "select_add",
    "add_buy",
    "reserve_ratio",
];

/// The fields of a patch that edit the script.
pub const SCRIPT_FIELDS: [&str; 9] = [
    "script",
    "set",
    "entry_drop",
    "entry_add",
    "exit_drop",
    "exit_add",
    "exit_held_drop",
    "exit_held_add",
    "select_add",
];

/// The fields of a definition that a run takes without a definition of its own (they change
/// no expression, so the runs share one evaluation).
const RUN_FIELDS: [&str; 4] = [
    "max_positions",
    "position_budget",
    "exit1_ratio",
    "minimum_purchasable_lots",
];

/// Whether a `portfolio` query recorded in the history has the form before `vary`: it cannot
/// be run again.
pub fn is_old_form(query: &Value) -> bool {
    let before_scripts = |strategy: &Value| strategy["definition"].get("declarations").is_some();
    (query["kind"] == "portfolio" || query["kind"] == "instruments")
        && before_scripts(&query["strategy"])
        || query["kind"] == "portfolio"
            && (query["initial_cash"].is_array()
                || query["settings"].is_array()
                || ["grid", "max_positions", "sell_reasons", "capital_use"]
                    .iter()
                    .any(|name| query.get(*name).is_some()))
}

/// The most axes of one query's `vary`.
pub const MAX_AXES: usize = 8;

/// The most definitions with their bindings of one query: their expressions are evaluated
/// together.
pub const MAX_SETS: usize = 64;

/// The most windows × runs of one query.
pub const MAX_RUNS: usize = 4000;

/// One definition with one binding of its parameters.
#[derive(Clone, Debug)]
pub struct ParameterSet {
    pub definition: Definition,
    pub values: Vec<(String, ParamValue)>,
}

/// One way of running the windows, as the query asks for it (the Service's Settings are
/// taken in when it is run).
#[derive(Clone, Debug)]
pub struct RunSpec {
    /// Per axis of `vary`: the label of this run.
    pub labels: Map<String, Value>,
    /// The index in [`Portfolio::sets`].
    pub set: usize,
    pub cash: Decimal,
    /// The Settings the candidates are qualified under; `None`: the Service's.
    pub settings: Option<Settings>,
    /// The minimum lots of the definition, in place of the Service's.
    pub lots: Option<u64>,
    /// In place of the definition's limits on the positions.
    pub allocation: Option<Allocation>,
    /// The limit on the positions in force.
    pub max_positions: Option<u32>,
    /// The most a new BUY spends on one instrument (quantity-engine.md §4.8b); none: no bound.
    pub position_budget: Option<u64>,
    /// The script the run was lowered from, after its edits as written (runs that differ only
    /// in blanks or comments share a set but not this); `None`: the strategy is no script.
    pub script: Option<std::sync::Arc<str>>,
}

/// The runs tried before a query that asks for `deflate`, counted by the caller from the
/// query history (docs/spec/qql.md §2.7b).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prior {
    /// The [`Portfolio::trial_keys`] of the earlier queries of the same family.
    pub keys: BTreeSet<String>,
    /// The saved Strategy whose history was counted; `None`: the query names none (a
    /// definition written in it), so nothing was counted.
    pub family: Option<String>,
    /// The Sharpe ratios earlier tries of the family had, with the sample they were measured
    /// over (the windows used): those of this query's sample give the variance among tries.
    pub sharpes: Vec<EarlierSharpe>,
    /// How many earlier queries of the family were read, and how many lines could not be
    /// used (a line that does not parse, or a query that cannot be compiled again). Such a
    /// line may have been a try, so the count is then incomplete and the result says so.
    pub lines_read: usize,
    pub lines_unreadable: usize,
}

/// The daily Sharpe ratio an earlier try had, kept in the history line of its query.
#[derive(Clone, Debug, PartialEq)]
pub struct EarlierSharpe {
    /// [`sample_of`] of the windows it was measured over.
    pub sample: String,
    /// Its [`Portfolio::trial_keys`] entry.
    pub trial: String,
    pub sharpe: f64,
}

/// A checked `portfolio` query.
#[derive(Clone, Debug)]
pub struct Portfolio {
    /// The canonical query, what a run is made again from.
    pub canonical: Value,
    /// SHA-256 of what decides the computation: the runs with their expressions in the
    /// DSL's canonical form, whatever the query's way of writing them.
    pub id: String,
    /// The definition before `vary`.
    pub definition: Definition,
    pub sets: Vec<ParameterSet>,
    pub runs: Vec<RunSpec>,
    pub axes: Vec<String>,
    pub from: Date,
    pub to: Date,
    /// The sessions of each window (each starting on a month's first session, or every
    /// `step` sessions from the period's first); `None`: one window, the period.
    pub sessions: Option<usize>,
    pub step: Option<usize>,
    pub costs: Costs,
    /// The broker's commission table (docs/spec/costs.md §3); `RATE` uses `commission_rate`.
    pub provider: Provider,
    pub compare: bool,
    /// Whether the result tells how much the best run owes to the choice among the runs
    /// (`deflated`, docs/spec/qql.md §2.7b).
    pub deflate: bool,
    /// Whether the `strategy` is a saved version `{id, version}` (not a definition written in
    /// the query, whose `source` is only what its caller says).
    pub named: bool,
    /// What `deflate` counts besides this query's runs; set by the caller, never part of the
    /// query (so not of its id).
    pub prior: Option<Prior>,
    /// The first day of the evaluation part: windows ending before it are the learning
    /// part, windows starting on or after it the evaluation part.
    pub split: Option<Date>,
    /// The axes whose runs one group averages.
    pub average: Vec<String>,
    /// Per axis not averaged: the label of the group the others are compared with.
    pub baseline: Option<Map<String, Value>>,
    /// The ways of dividing the windows in a group: `part`, `start_year`.
    pub by: Vec<String>,
}

impl Portfolio {
    /// The saved Strategy this query tries, if it names one: runs of the same Strategy are
    /// counted together for `deflate`. A query with a definition written in it has none, its
    /// `source` being only what the caller wrote, unless it is `rerun` from the history, where
    /// the `source` is the one the first run recorded.
    pub fn family(&self, rerun: bool) -> Option<&str> {
        (self.named || rerun)
            .then(|| self.canonical["source"]["id"].as_str())
            .flatten()
    }

    /// The labels of the runs that name no Settings of their own (a `settings` of the query,
    /// or of a `vary` patch): they would take the Service's, which a new query may not leave
    /// to it (docs/spec/qql.md, the principle of the query's conditions). A line of the
    /// history from before that is run again with the Settings it recorded, and is not asked.
    pub fn runs_without_settings(&self) -> Vec<Value> {
        self.runs
            .iter()
            .filter(|run| run.settings.is_none())
            .map(|run| Value::Object(run.labels.clone()))
            .collect()
    }

    /// Per run, what makes it a different try (`None` for a run whose definition does not
    /// compile): its definition's computation, its cash, the Settings it ran with and its
    /// limits, and the costs; not the labels, the period or the windows, so running the same
    /// try over another period is not another try. A run that leaves its Settings to the
    /// Service's has the Service's (`service`, the ones the run was made with: a history line
    /// records them): another budget or lot count is another try. A run whose Settings are
    /// not known (the line recorded none) or whose definition does not compile has `None`.
    pub fn trial_keys(&self, service: Option<&Settings>) -> Vec<Option<String>> {
        self.keys_with(|run| match (run.settings, service) {
            (Some(own), _) => Some(own),
            (None, Some(service)) => Some(Settings {
                minimum_purchasable_lots: run.lots.unwrap_or(service.minimum_purchasable_lots),
                ..*service
            }),
            (None, None) => None,
        })
    }

    /// [`Portfolio::trial_keys`] of the runs `made` (a run of this query, with the Settings it
    /// was made with).
    fn trial_keys_of(&self, made: &[Run]) -> Vec<Option<String>> {
        let effective: Vec<Settings> = made.iter().map(|run| run.settings).collect();
        let mut at = 0;
        self.keys_with(|_| {
            at += 1;
            effective.get(at - 1).copied()
        })
    }

    fn keys_with(
        &self,
        mut effective: impl FnMut(&RunSpec) -> Option<Settings>,
    ) -> Vec<Option<String>> {
        let costs = json!({
            "commission_rate": self.costs.commission_rate,
            "slippage_bps": self.costs.slippage_bps,
            "provider": self.provider.id(),
            "withholding_tax": self.costs.withholding_tax,
        });
        let identities: Vec<Option<Value>> = self
            .sets
            .iter()
            .map(|set| identity_of(&set.definition, &set.values))
            .collect();
        self.runs
            .iter()
            .map(|run| {
                let identity = identities[run.set].clone();
                let effective = effective(run)?;
                let identity = identity?;
                let mut one = run_identity(run, self.sets[run.set].definition.exit1_ratio);
                let fields = one.as_object_mut().expect("an object");
                fields.remove("set");
                // The Settings in force, whoever gave them.
                fields.insert("settings".into(), settings_json(&effective));
                fields.remove("lots");
                Some(hex(&Sha256::digest(
                    json!({"definition": identity, "run": one, "costs": costs})
                        .to_string()
                        .as_bytes(),
                )))
            })
            .collect()
    }
}

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

/// A strategy resolved: the source it is written from (`{"script", "max_positions"?, ...}`,
/// which patches edit) and the definition it lowers to (Feature calls expanded).
#[derive(Clone, Debug)]
pub struct Resolved {
    pub source: Value,
    pub definition: Definition,
}

/// Applies the script-editing fields of a patch, in a fixed order, to `script`.
fn edit_script(script: &str, patch: &Map<String, Value>) -> Result<String, QqlError> {
    use qrp_strategy::script::{Call, add_condition, drop_condition, set_variable};
    let refused =
        |found: qrp_strategy::script::ScriptDiagnostic| QqlError::new(found.code, found.message);
    let mut script = script.to_owned();
    if let Some(value) = patch.get("script") {
        let Value::String(text) = value else {
            return Err(invalid("script は文字列です"));
        };
        script = text.clone();
    }
    if let Some(value) = patch.get("set") {
        let Value::Object(set) = value else {
            return Err(invalid("set は {変数名: 式} のobjectです"));
        };
        for (name, body) in set {
            let Value::String(body) = body else {
                return Err(invalid(format!("set の `{name}` は式の文字列です")));
            };
            script = set_variable(&script, name, body).map_err(refused)?;
        }
    }
    let texts = |name: &str| -> Result<Vec<String>, QqlError> {
        match patch.get(name) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|i| {
                    i.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| invalid(format!("{name} は文字列の配列です")))
                })
                .collect(),
            Some(_) => Err(invalid(format!("{name} は文字列の配列です"))),
        }
    };
    for (field, call, add) in [
        ("entry_drop", Call::Entry, false),
        ("entry_add", Call::Entry, true),
        ("exit_drop", Call::Exit, false),
        ("exit_add", Call::Exit, true),
        ("exit_held_drop", Call::ExitHeld, false),
        ("exit_held_add", Call::ExitHeld, true),
        ("select_add", Call::Select, true),
    ] {
        for text in texts(field)? {
            script = if add {
                add_condition(&script, call, &text)
            } else {
                drop_condition(&script, call, &text)
            }
            .map_err(refused)?;
        }
    }
    Ok(script)
}

/// One option of an axis: its label and what it changes.
struct AxisOption {
    label: Value,
    patch: Map<String, Value>,
}

struct Axis {
    name: String,
    options: Vec<AxisOption>,
}

/// The axes of `vary`, each checked; no two axes change one field (`filter_and` adds up).
fn axes_of(value: &Value) -> Result<Vec<Axis>, QqlError> {
    let items = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Array(items) if (1..=MAX_AXES).contains(&items.len()) => items,
        _ => {
            return Err(invalid(format!(
                "vary は1〜{MAX_AXES}個の軸の配列か null です"
            )));
        }
    };
    let mut axes: Vec<Axis> = Vec::new();
    let mut changed: Vec<(String, String)> = Vec::new();
    // The axes that replace the whole script, and those that edit it.
    let mut replacing: Vec<String> = Vec::new();
    let mut editing: Vec<String> = Vec::new();
    for item in items {
        let Value::Object(axis) = item else {
            return Err(invalid("vary の軸は object です"));
        };
        let name = match axis.get("name") {
            Some(Value::String(name)) if !name.is_empty() => name.clone(),
            _ => return Err(invalid("vary の軸には name（文字列）が要ります")),
        };
        if axes.iter().any(|a| a.name == name) {
            return Err(invalid(format!("vary の軸 `{name}` が2回あります")));
        }
        let options = match (
            axis.get("parameter"),
            axis.get("values"),
            axis.get("patches"),
        ) {
            (Some(Value::String(parameter)), Some(Value::Array(values)), None)
                if axis.len() == 3 && !values.is_empty() =>
            {
                if !values.iter().all(|v| v.is_number() || v.is_boolean()) {
                    return Err(invalid(format!(
                        "vary `{name}` の values は数値か真偽値です"
                    )));
                }
                // The same value however written (1 and 1.0 are one value).
                let same = |a: &Value, b: &Value| match (a, b) {
                    (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
                    _ => a == b,
                };
                if (1..values.len()).any(|k| values[..k].iter().any(|x| same(x, &values[k]))) {
                    return Err(invalid(format!("vary `{name}` に同じ値が2回あります")));
                }
                values
                    .iter()
                    .map(|value| {
                        let mut parameters = Map::new();
                        parameters.insert(parameter.clone(), value.clone());
                        let mut patch = Map::new();
                        patch.insert("parameters".into(), Value::Object(parameters));
                        AxisOption {
                            label: value.clone(),
                            patch,
                        }
                    })
                    .collect::<Vec<_>>()
            }
            (None, None, Some(Value::Object(patches)))
                if axis.len() == 2 && !patches.is_empty() =>
            {
                let mut options = Vec::with_capacity(patches.len());
                for (label, patch) in patches {
                    let Value::Object(patch) = patch else {
                        return Err(invalid(format!(
                            "vary `{name}` の `{label}` は差し替えの object です"
                        )));
                    };
                    if let Some(unknown) =
                        patch.keys().find(|k| !PATCH_FIELDS.contains(&k.as_str()))
                    {
                        return Err(invalid(format!(
                            "vary `{name}` の `{label}` に知らない項目 `{unknown}` があります（{}）",
                            PATCH_FIELDS.join(", ")
                        )));
                    }
                    options.push(AxisOption {
                        label: json!(label),
                        patch: patch.clone(),
                    });
                }
                options
            }
            _ => {
                return Err(invalid(format!(
                    "vary `{name}` は {{\"name\", \"patches\": {{ラベル: 差し替え}}}} か {{\"name\", \"parameter\", \"values\": [...]}} です"
                )));
            }
        };
        // What the axis changes: a parameter by its name.
        let mut fields: Vec<String> = Vec::new();
        for option in &options {
            for (field, value) in &option.patch {
                match (field.as_str(), value) {
                    ("parameters", Value::Object(parameters)) => {
                        fields.extend(parameters.keys().map(|p| format!("${p}")));
                    }
                    ("set", Value::Object(set)) => {
                        fields.extend(set.keys().map(|v| format!("set:{v}")));
                    }
                    // Conditions added to a call add up; dropped ones are the call's.
                    ("entry_add" | "exit_add" | "exit_held_add" | "select_add", _) => {}
                    ("entry_drop", _) => fields.push("entry_drop".into()),
                    ("exit_drop", _) => fields.push("exit_drop".into()),
                    ("exit_held_drop", _) => fields.push("exit_held_drop".into()),
                    _ => fields.push(field.clone()),
                }
            }
        }
        fields.sort();
        fields.dedup();
        if options
            .iter()
            .any(|o| o.patch.keys().any(|k| k == "script"))
        {
            replacing.push(name.clone());
        }
        if options.iter().any(|o| {
            o.patch
                .keys()
                .any(|k| k != "script" && SCRIPT_FIELDS.contains(&k.as_str()))
        }) {
            editing.push(name.clone());
        }
        if let (Some(a), Some(b)) = (
            replacing.first(),
            editing.iter().find(|e| replacing.first() != Some(*e)),
        ) {
            return Err(invalid(format!(
                "vary `{a}` が script を差し替えるので、`{b}` はその script を編集できません（同じ軸にまとめるか、片方を script の中に書いてください）"
            )));
        }
        for field in fields {
            if let Some((other, _)) = changed.iter().find(|(_, f)| *f == field) {
                return Err(invalid(format!(
                    "vary `{other}` と `{name}` が同じ項目 `{field}` を差し替えています"
                )));
            }
            changed.push((name.clone(), field));
        }
        axes.push(Axis { name, options });
    }
    Ok(axes)
}

/// An amount of cash.
fn cash_of(value: &Value) -> Result<Decimal, QqlError> {
    match value {
        Value::Number(n) => n.to_string().parse::<Decimal>().ok(),
        Value::String(s) => s.trim().parse::<Decimal>().ok(),
        _ => None,
    }
    .ok_or_else(|| {
        invalid("initial_cash は1つの金額（数値）です。複数の金額は vary の patches で振ります")
    })
}

/// The canonical text of what `definition` bound to `values` evaluates: its expressions in
/// the DSL's canonical form and every value that decides the run (`None`: it does not
/// compile, and the run says why).
fn identity_of(definition: &Definition, values: &[(String, ParamValue)]) -> Option<Value> {
    let bound: Vec<(&str, ParamValue)> = values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let strategy = qrp_strategy::Strategy::compile(definition, &bound).ok()?;
    let parameters: Map<String, Value> = values
        .iter()
        .map(|(name, value)| {
            let value = match value {
                // The same number as the Number it may be written as, where a double holds it.
                ParamValue::Int(v) if v.unsigned_abs() <= 1 << 53 => json!(*v as f64),
                ParamValue::Int(v) => json!(v),
                ParamValue::Number(v) => json!(v),
                ParamValue::Bool(v) => json!(v),
            };
            (name.clone(), value)
        })
        .collect();
    let mut identity = json!({
        "filter": strategy.filter.as_ref().map(|p| p.canonical()),
        "entry": strategy.entry.canonical(),
        "exit": strategy.exit.canonical(),
        "exit1": strategy.exit1.as_ref().map(|p| p.canonical()),
        "parameters": parameters,
        "entry_threshold": strategy.entry_threshold,
        "declarations": definition.declarations.trim(),
    });
    // Only a Strategy with a Selection has the key, so that the identity of every other is
    // what it was.
    if let Some(selection) = &strategy.selection {
        identity["selection"] = json!(selection.canonical());
    }
    // The Exit of the market, beside the Exit a held instrument is sold by (which has the
    // `exit_held` terms in it): where the two differ, the buys they stop differ.
    if let Some(buy_exit) = &strategy.buy_exit {
        identity["buy_exit"] = json!(buy_exit.canonical());
    }
    Some(identity)
}

/// Checks a `portfolio` query. `resolve` gives the definition of its `strategy` (a saved
/// version `{"id", "version"}` or `{"definition": {...}}`), with the caller's code when it
/// cannot.
pub fn compile(
    query: &Value,
    resolve: &dyn Fn(&Value) -> Result<Resolved, QqlError>,
) -> Result<Portfolio, QqlError> {
    compile_up_to(query, resolve, MAX_SETS)
}

/// [`compile`] with `most_sets` in place of [`MAX_SETS`]: for a caller that runs the sets one
/// after another and does not evaluate their expressions together (`instruments`).
pub(crate) fn compile_up_to(
    query: &Value,
    resolve: &dyn Fn(&Value) -> Result<Resolved, QqlError>,
    most_sets: usize,
) -> Result<Portfolio, QqlError> {
    let Value::Object(map) = query else {
        return Err(invalid("問い合わせはJSONのobjectです"));
    };
    if let Some(unknown) = map
        .keys()
        .find(|k| !FIELDS.contains(&k.as_str()) && *k != "select")
    {
        let hint = if ["grid", "max_positions"].contains(&unknown.as_str()) {
            "（軸は vary に書きます）"
        } else if ["sell_reasons", "capital_use"].contains(&unknown.as_str()) {
            "（常に計算します。select で読みます）"
        } else {
            ""
        };
        return Err(invalid(format!(
            "知らない項目 `{unknown}` があります{hint}（{}、select）",
            FIELDS.join(", ")
        )));
    }
    let field = |name: &str| map.get(name).unwrap_or(&Value::Null);
    if field("kind") != "portfolio" {
        return Err(invalid("kind は \"portfolio\" です"));
    }
    check_select(field("select"))?;
    let strategy = field("strategy");
    let named = matches!(strategy, Value::Object(s) if !s.contains_key("definition"));
    let source = match strategy {
        Value::Object(s) if s.contains_key("definition") && s.len() == 1 => field("source").clone(),
        Value::Object(s)
            if s.len() == 2
                && s["id"].is_string()
                && s.get("version").is_some_and(Value::is_u64) =>
        {
            strategy.clone()
        }
        _ => {
            return Err(invalid(
                "strategy は保存した版 {\"id\", \"version\"} か {\"definition\": {...}} です",
            ));
        }
    };
    let Resolved {
        source: base,
        definition,
    } = resolve(strategy)?;
    let parameters = match field("parameters") {
        Value::Null => Map::new(),
        Value::Object(p) => p.clone(),
        _ => return Err(invalid("parameters は {名前: 値} のobjectです")),
    };
    let axes = axes_of(field("vary"))?;
    let period = field("period");
    let (from, to) = (
        day(&period["from"], "period.from")?,
        day(&period["to"], "period.to")?,
    );
    if from > to {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "period.from は period.to 以前にします",
        ));
    }
    let (sessions, step) = match field("windows") {
        Value::Null => (None, None),
        Value::Object(w) => {
            if let Some(unknown) = w.keys().find(|k| *k != "sessions" && *k != "step_sessions") {
                return Err(invalid(format!(
                    "windows に知らない項目 `{unknown}` があります（sessions, step_sessions）"
                )));
            }
            let n = match w.get("sessions").and_then(Value::as_u64) {
                Some(n) if (1..=2500).contains(&n) => n as usize,
                _ => return Err(invalid("windows.sessions は1〜2500の整数です")),
            };
            let step = match w.get("step_sessions") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(s) if (1..=2500).contains(&s) => Some(s as usize),
                    _ => return Err(invalid("windows.step_sessions は1〜2500の整数です")),
                },
            };
            (Some(n), step)
        }
        _ => {
            return Err(invalid(
                "windows は {\"sessions\": n, \"step_sessions\"?: s}（各月の最初の観測市場日、または期間の最初の日から s 日おきに n 日）か null です",
            ));
        }
    };
    let cash = match field("initial_cash") {
        Value::Null => {
            return Err(QqlError::new(
                "PREVIEW_CONDITION_REQUIRED",
                "初期資金が未設定です",
            ));
        }
        one => cash_of(one)?,
    };
    let settings = match field("settings") {
        Value::Null => None,
        Value::Array(_) => {
            return Err(invalid(
                "settings は1つの object です。複数の条件は vary の patches で振ります",
            ));
        }
        one => Some(settings_of(one)?),
    };
    let number = |name: &str, label: &str| match field(name) {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        Value::Null => Err(QqlError::new(
            "PREVIEW_CONDITION_REQUIRED",
            format!("{label}が未設定です（0の場合も明示してください）"),
        )),
        _ => Err(invalid(format!("{label}は数値で指定します"))),
    };
    let costs = Costs {
        commission_rate: number("commission_rate", "手数料率")?,
        slippage_bps: number("slippage_bps", "slippage")?,
        withholding_tax: match field("withholding_tax") {
            Value::Null => false,
            Value::Bool(b) => *b,
            _ => return Err(invalid("withholding_tax は真偽値です")),
        },
    };
    let provider = match field("provider") {
        Value::Null => Provider::Rate,
        Value::String(id) => Provider::from_id(id).ok_or_else(|| {
            invalid(
                "provider は RATE・TACHIBANA・IB_FIXED・MOOMOO・KABU_SOR・KABU_NO_SOR のどれかです",
            )
        })?,
        _ => return Err(invalid("provider は文字列です")),
    };
    let size = axes
        .iter()
        .fold(1usize, |n, a| n.saturating_mul(a.options.len()));
    if size > MAX_RUNS {
        return Err(QqlError::new(
            "QQL_LIMIT_EXCEEDED",
            format!("vary の組み合わせが{size}通りです（窓×流し方で{MAX_RUNS}本まで）"),
        ));
    }
    // Every combination of the axes' options, the last axis the fastest.
    let mut combinations: Vec<Vec<&AxisOption>> = vec![Vec::new()];
    for axis in &axes {
        combinations = combinations
            .iter()
            .flat_map(|chosen| {
                axis.options.iter().map(move |option| {
                    let mut chosen = chosen.clone();
                    chosen.push(option);
                    chosen
                })
            })
            .collect();
    }
    let mut sets: Vec<ParameterSet> = Vec::new();
    // Per set, what it evaluates, for the runs that write the same thing another way.
    let mut identities: Vec<Value> = Vec::new();
    let mut memo: std::collections::HashMap<String, usize> = Default::default();
    // One copy of each distinct script, shared by the runs that have it (runs that differ only
    // in cash or Settings are many, a script can be large).
    let mut scripts: std::collections::HashMap<String, std::sync::Arc<str>> = Default::default();
    let mut runs: Vec<RunSpec> = Vec::with_capacity(combinations.len());
    let mut seen: std::collections::HashMap<String, Value> = Default::default();
    for chosen in combinations {
        let labels: Map<String, Value> = axes
            .iter()
            .zip(&chosen)
            .map(|(axis, option)| (axis.name.clone(), option.label.clone()))
            .collect();
        let at = || {
            if axes.is_empty() {
                String::new()
            } else {
                format!("vary {}: ", Value::Object(labels.clone()))
            }
        };
        let mut patched = base.clone();
        let mut binding = parameters.clone();
        let (mut run_cash, mut run_settings) = (cash, settings);
        // The run's own holding rule (quantity-engine.md §4.9); neither: the legacy rule.
        let (mut run_add_buy, mut run_reserve): (Option<AddBuy>, Option<f64>) = (None, None);
        for option in &chosen {
            for (name, value) in &option.patch {
                match name.as_str() {
                    "parameters" => match value {
                        Value::Object(p) => binding.extend(p.clone()),
                        _ => {
                            return Err(invalid(format!(
                                "{}parameters は {{名前: 値}} のobjectです",
                                at()
                            )));
                        }
                    },
                    "initial_cash" => run_cash = cash_of(value)?,
                    "settings" => run_settings = Some(settings_of(value)?),
                    "add_buy" => {
                        run_add_buy = match value {
                            Value::Null => None,
                            Value::String(s) if s == "forbid" => Some(AddBuy::Forbid),
                            Value::String(s) if s == "merge" => Some(AddBuy::Merge),
                            Value::String(s) if s == "lots" => Some(AddBuy::Lots),
                            _ => {
                                return Err(invalid(format!(
                                    "{}add_buy は \"forbid\"（保有中は買わない）、\"merge\"（買い増し）、\"lots\"（別ロットで買い増し）です",
                                    at()
                                )));
                            }
                        }
                    }
                    "reserve_ratio" => {
                        run_reserve = match value {
                            Value::Null => None,
                            Value::Number(n) => match n.as_f64() {
                                Some(r) if r.is_finite() && (0.0..1.0).contains(&r) => Some(r),
                                _ => {
                                    return Err(invalid(format!(
                                        "{}reserve_ratio は0以上1未満の数です",
                                        at()
                                    )));
                                }
                            },
                            _ => {
                                return Err(invalid(format!("{}reserve_ratio は数値です", at())));
                            }
                        }
                    }
                    field if SCRIPT_FIELDS.contains(&field) => {}
                    _ => patched[name.as_str()] = value.clone(),
                }
            }
            if option
                .patch
                .keys()
                .any(|k| SCRIPT_FIELDS.contains(&k.as_str()))
            {
                let script = patched["script"].as_str().unwrap_or_default().to_owned();
                let edited = edit_script(&script, &option.patch)
                    .map_err(|e| QqlError::new(e.code, format!("{}{}", at(), e.message)))?;
                patched["script"] = json!(edited);
            }
        }
        // The run's own limits and lots: the definition of the set keeps the base's, so
        // that runs differing only in them share it.
        let of = |value: &Value| {
            // The holding limit is the run's (read below), not part of the Strategy's source.
            let mut source = value.clone();
            if let Some(fields) = source.as_object_mut() {
                fields.remove("max_positions");
                fields.remove("position_budget");
            }
            let value = &source;
            if *value == base {
                Ok(definition.clone())
            } else {
                let mut resolved = resolve(&json!({"definition": value}))?.definition;
                // `exit1_ratio` is a run's number, not part of the script's source.
                match value.get("exit1_ratio") {
                    None => {}
                    Some(Value::Null) => resolved.exit1_ratio = None,
                    Some(ratio) => {
                        resolved.exit1_ratio = Some(ratio.as_f64().ok_or_else(|| {
                            invalid(format!("{}exit1_ratio は数値です（{ratio}）", at()))
                        })?);
                    }
                }
                Ok(resolved)
            }
        };
        let full = of(&patched)?;
        // The run's minimum lots are the run's own (not the definition's: strategy.md §2.1).
        let lots = match patched.get("minimum_purchasable_lots") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64().filter(|n| *n >= 1).ok_or_else(|| {
                invalid(format!(
                    "{}minimum_purchasable_lots は1以上の整数です（{value}）",
                    at()
                ))
            })?),
        };
        let script = patched["script"].as_str().map(|text| {
            scripts
                .entry(text.to_owned())
                .or_insert_with(|| text.into())
                .clone()
        });
        let mut shared = patched.clone();
        for name in RUN_FIELDS {
            match base.get(name) {
                Some(value) => shared[name] = value.clone(),
                None => {
                    shared.as_object_mut().expect("an object").remove(name);
                }
            }
        }
        let key = format!("{shared}\n{}", Value::Object(binding.clone()));
        let set = match memo.get(&key) {
            Some(set) => *set,
            None => {
                let values = qrp_strategy::parameter_values(&binding)
                    .ok_or_else(|| invalid("parameters の値は数値か真偽値です"))?;
                let definition = of(&shared)?;
                let bound: Vec<(&str, ParamValue)> =
                    values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
                // With axes every set is bound here, so that a name the definition does not
                // declare or a value of another type is refused before any set runs.
                if !axes.is_empty()
                    && let Err(diagnostics) = qrp_strategy::Strategy::compile(&definition, &bound)
                {
                    let first = &diagnostics[0].diagnostic;
                    return Err(QqlError::new(
                        first.code,
                        format!("{}{}", at(), first.message),
                    ));
                }
                let identity = identity_of(&definition, &values)
                    .unwrap_or_else(|| json!({"text": shared, "binding": binding}));
                let set = match identities.iter().position(|i| *i == identity) {
                    Some(set) => set,
                    None => {
                        if sets.len() == most_sets {
                            return Err(invalid(format!(
                                "式か parameter の違う組が{most_sets}通りを超えます"
                            )));
                        }
                        identities.push(identity);
                        sets.push(ParameterSet { definition, values });
                        sets.len() - 1
                    }
                };
                memo.insert(key, set);
                set
            }
        };
        let own = &sets[set].definition;
        if full.exit1_ratio != own.exit1_ratio {
            let bound: Vec<(&str, ParamValue)> = sets[set]
                .values
                .iter()
                .map(|(n, v)| (n.as_str(), *v))
                .collect();
            if let Err(diagnostics) = qrp_strategy::Strategy::compile(&full, &bound) {
                let first = &diagnostics[0].diagnostic;
                return Err(QqlError::new(
                    first.code,
                    format!("{}{}", at(), first.message),
                ));
            }
        }
        // The run's holding limit is the run's own (not the definition's: strategy.md §2.1);
        // absent or null is no limit.
        let slots = match patched.get("max_positions") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .filter(|n| (1..=u32::MAX as u64).contains(n))
                    .ok_or_else(|| {
                        invalid(format!(
                            "{}max_positions は1以上の整数です（{value}）",
                            at()
                        ))
                    })? as u32,
            ),
        };
        // A holding rule holds no limit: the two are not given together.
        if slots.is_some() && (run_add_buy.is_some() || run_reserve.is_some()) {
            return Err(QqlError::new(
                qrp_strategy::HOLDING_WITH_MAX_POSITIONS,
                format!(
                    "{}max_positions は add_buy・reserve_ratio と一緒には指定できません（保有ルールを指定した流し方は上限を持ちません）",
                    at()
                ),
            ));
        }
        // The run's spend per instrument is the run's own too (quantity-engine.md §4.8b).
        let budget = match patched.get("position_budget") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64().filter(|n| *n >= 1).ok_or_else(|| {
                invalid(format!(
                    "{}position_budget は1以上の整数（円）です（{value}）",
                    at()
                ))
            })?),
        };
        if budget.is_some() && (run_add_buy.is_some() || run_reserve.is_some()) {
            return Err(QqlError::new(
                qrp_strategy::HOLDING_WITH_POSITION_BUDGET,
                format!(
                    "{}position_budget は add_buy・reserve_ratio と一緒には指定できません",
                    at()
                ),
            ));
        }
        let allocation = (slots.is_some()
            || budget.is_some()
            || full.exit1_ratio != own.exit1_ratio
            || run_add_buy.is_some()
            || run_reserve.is_some())
        .then_some(Allocation {
            max_positions: slots,
            position_budget: budget,
            exit1_ratio: full.exit1_ratio,
            ..full.stage_allocation()
        })
        .map(|allocation| allocation.holding(run_add_buy, run_reserve));
        let spec = RunSpec {
            labels,
            set,
            cash: run_cash,
            settings: run_settings,
            lots,
            allocation,
            max_positions: slots,
            position_budget: budget,
            script,
        };
        let same = run_identity(&spec, own.exit1_ratio).to_string();
        if let Some(other) = seen.insert(same, Value::Object(spec.labels.clone())) {
            return Err(QqlError::new(
                "QQL_DUPLICATE_RUN",
                format!(
                    "同じ流し方が2つあります: {other} と {}",
                    Value::Object(spec.labels.clone())
                ),
            ));
        }
        runs.push(spec);
    }
    let compare = match field("compare") {
        Value::Null => false,
        Value::Bool(b) => *b,
        _ => return Err(invalid("compare は真偽値です")),
    };
    if compare && runs.len() < 2 {
        return Err(invalid("compare には2つ以上の流し方（vary）が要ります"));
    }
    let deflate = match field("deflate") {
        Value::Null => false,
        Value::Bool(b) => *b,
        _ => return Err(invalid("deflate は真偽値です")),
    };
    let split = match field("split") {
        Value::Null => None,
        Value::Object(s) if s.len() == 1 && s.contains_key("at") => {
            let at = day(&s["at"], "split.at")?;
            if at <= from || at > to {
                return Err(QqlError::new(
                    "INVALID_RANGE",
                    "split.at は period.from より後、period.to 以前の日にします",
                ));
            }
            if sessions.is_none() {
                return Err(invalid("split には windows が要ります"));
            }
            Some(at)
        }
        _ => {
            return Err(invalid(
                "split は {\"at\": \"YYYY-MM-DD\"}（評価の部の最初の日）か null です",
            ));
        }
    };
    let names = |value: &Value, what: &str| -> Result<Vec<String>, QqlError> {
        match value {
            Value::Null => Ok(Vec::new()),
            Value::Array(items) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| invalid(format!("{what} は文字列の配列です")))
                })
                .collect(),
            _ => Err(invalid(format!("{what} は文字列の配列です"))),
        }
    };
    let average = names(field("average"), "average")?;
    if let Some(unknown) = average.iter().find(|a| !axes.iter().any(|x| x.name == **a)) {
        return Err(invalid(format!(
            "average の `{unknown}` は vary の軸にありません"
        )));
    }
    let baseline = match field("baseline") {
        Value::Null => None,
        Value::Object(b) => {
            for axis in axes.iter().filter(|a| !average.contains(&a.name)) {
                let Some(label) = b.get(&axis.name) else {
                    return Err(invalid(format!(
                        "baseline には平均しない軸 `{}` のラベルが要ります",
                        axis.name
                    )));
                };
                if !axis.options.iter().any(|o| o.label == *label) {
                    return Err(invalid(format!(
                        "baseline の `{}` に {label} はありません",
                        axis.name
                    )));
                }
            }
            if let Some(unknown) = b
                .keys()
                .find(|k| average.contains(k) || !axes.iter().any(|x| x.name == **k))
            {
                return Err(invalid(format!(
                    "baseline の `{unknown}` は平均しない vary の軸ではありません"
                )));
            }
            Some(b.clone())
        }
        _ => return Err(invalid("baseline は {軸の名前: ラベル} です")),
    };
    let by = names(field("by"), "by")?;
    for item in &by {
        match item.as_str() {
            "part" if split.is_none() => return Err(invalid("by の part には split が要ります")),
            "start_year" if sessions.is_none() => {
                return Err(invalid("by の start_year には windows が要ります"));
            }
            "part" | "start_year" => {}
            _ => {
                return Err(invalid(format!(
                    "by の `{item}` はありません（part, start_year）"
                )));
            }
        }
    }
    let mut canonical = json!({
        "kind": "portfolio",
        "strategy": {"definition": base},
        "parameters": parameters,
        "period": {"from": from.to_string(), "to": to.to_string()},
        "windows": sessions.map(|n| match step {
            None => json!({"sessions": n}),
            Some(s) => json!({"sessions": n, "step_sessions": s}),
        }),
        "initial_cash": cash.to_string(),
        "commission_rate": costs.commission_rate,
        "slippage_bps": costs.slippage_bps,
        "compare": compare,
    });
    if deflate {
        canonical["deflate"] = json!(true);
    }
    if !source.is_null() {
        canonical["source"] = source;
    }
    if let Some(settings) = &settings {
        canonical["settings"] = settings_json(settings);
    }
    if let Some(at) = split {
        canonical["split"] = json!({"at": at.to_string()});
    }
    for name in ["vary", "average", "baseline", "by"] {
        if !field(name).is_null() {
            canonical[name] = field(name).clone();
        }
    }
    if provider != Provider::Rate {
        canonical["provider"] = json!(provider.id());
    }
    if costs.withholding_tax {
        canonical["withholding_tax"] = json!(true);
    }
    // What decides the computation and the groups, however the query writes it.
    let mut identity = canonical.clone();
    let decided = identity.as_object_mut().expect("an object");
    for name in [
        "strategy",
        "source",
        "parameters",
        "vary",
        "initial_cash",
        "settings",
    ] {
        decided.remove(name);
    }
    decided.insert("sets".into(), Value::Array(identities));
    decided.insert(
        "runs".into(),
        runs.iter()
            .map(|run| {
                let mut one = run_identity(run, sets[run.set].definition.exit1_ratio);
                one["labels"] = Value::Object(run.labels.clone());
                one
            })
            .collect(),
    );
    let id = hex(&Sha256::digest(identity.to_string().as_bytes()));
    Ok(Portfolio {
        canonical,
        id,
        definition,
        sets,
        runs,
        axes: axes.into_iter().map(|a| a.name).collect(),
        from,
        to,
        sessions,
        step,
        costs,
        provider,
        compare,
        deflate,
        prior: None,
        named,
        split,
        average,
        baseline,
        by,
    })
}

/// What decides a run's computation, its labels aside.
/// `set_ratio` is the share the run's set (the base's) sells at the first stage.
fn run_identity(run: &RunSpec, set_ratio: Option<f64>) -> Value {
    let mut identity = json!({
        "set": run.set,
        "cash": run.cash.to_string(),
        "settings": run.settings.as_ref().map(settings_json),
        "lots": if run.settings.is_some() { None } else { run.lots },
        "max_positions": run.allocation.and_then(|a| a.max_positions),
    });
    // Only a run with a budget has the key, so that the id of every other query stays what it was.
    if let Some(budget) = run.allocation.and_then(|a| a.position_budget) {
        identity["position_budget"] = json!(budget);
    }
    // Only a run that changes the first stage's share has the key, so the id of every other
    // query stays what it was. A run that drops a base's share (null: the half) has it too,
    // as null: it is not the base's run.
    if let Some(allocation) = run.allocation
        && (allocation.exit1_ratio.is_some() || set_ratio.is_some())
    {
        identity["exit1_ratio"] = json!(allocation.exit1_ratio);
    }
    // Only a run with its own holding rule has these keys, so that the id of every other
    // query stays what it was.
    if let Some(allocation) = run.allocation
        && allocation.is_explicit()
    {
        identity["add_buy"] = json!(match allocation.add_buy {
            Some(AddBuy::Forbid) => "forbid",
            Some(AddBuy::Lots) => "lots",
            _ => "merge",
        });
        identity["reserve_ratio"] = json!(allocation.reserve_ratio);
    }
    identity
}

/// A Settings of `settings`: positive integers `target_gross_budget_jpy` and
/// `minimum_purchasable_lots`, or `budget_follows_cash: true` in place of (or beside) the
/// budget, as the saved Settings have it (the budget then follows the Strategy's cash).
fn settings_of(value: &Value) -> Result<Settings, QqlError> {
    let bad = || {
        invalid(
            "settings の各要素は {\"target_gross_budget_jpy\": 正の整数, \"minimum_purchasable_lots\": 正の整数, \"budget_follows_cash\"?: 真偽値} です（budget_follows_cash が true なら予算は省略できます）",
        )
    };
    let Value::Object(map) = value else {
        return Err(bad());
    };
    let positive = |name: &str| {
        map.get(name)
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .ok_or_else(bad)
    };
    const KEYS: [&str; 3] = [
        "target_gross_budget_jpy",
        "minimum_purchasable_lots",
        "budget_follows_cash",
    ];
    if map.keys().any(|key| !KEYS.contains(&key.as_str())) {
        return Err(bad());
    }
    let follows = match map.get("budget_follows_cash") {
        None => false,
        Some(Value::Bool(follows)) => *follows,
        Some(_) => return Err(bad()),
    };
    if map.contains_key("target_gross_budget_jpy") || !follows {
        positive("target_gross_budget_jpy")?;
    }
    Ok(Settings {
        target_gross_budget_jpy: positive("target_gross_budget_jpy").unwrap_or(0),
        minimum_purchasable_lots: positive("minimum_purchasable_lots")?,
    }
    .following_cash(follows))
}

fn settings_json(settings: &Settings) -> Value {
    if settings.target_gross_budget_jpy == NO_BUDGET_CAP {
        return json!({
            "budget_follows_cash": true,
            "minimum_purchasable_lots": settings.minimum_purchasable_lots,
        });
    }
    json!({
        "target_gross_budget_jpy": settings.target_gross_budget_jpy,
        "minimum_purchasable_lots": settings.minimum_purchasable_lots,
    })
}

/// The windows of `portfolio` as ranges of `calendar` (every observed market day): one
/// per month whose first session is in the period (or, with a step, one every `step`
/// sessions from the period's first) and whose `sessions` days end in it, or the period's
/// days.
fn windows(portfolio: &Portfolio, calendar: &[Date]) -> Vec<std::ops::Range<usize>> {
    let first = calendar.partition_point(|d| *d < portfolio.from);
    let end = calendar.partition_point(|d| *d <= portfolio.to);
    if first >= end {
        return Vec::new();
    }
    let Some(n) = portfolio.sessions else {
        return std::iter::once(first..end).collect();
    };
    let month = |d: Date| {
        let (y, m, _) = d.ymd();
        (y, m)
    };
    if let Some(step) = portfolio.step {
        return (first..end)
            .step_by(step)
            .filter(|&k| k + n <= end)
            .map(|k| k..k + n)
            .collect();
    }
    (first..end)
        .filter(|&k| k == 0 || month(calendar[k - 1]) != month(calendar[k]))
        .filter(|&k| k + n <= end)
        .map(|k| k..k + n)
        .collect()
}

/// Runs `portfolio` over `view` under its Settings, or the Service's `settings` when it
/// names none, in `scratch`, a directory owned by this run and emptied afterwards.
pub fn run(
    view: &mut View,
    settings: Option<&Settings>,
    portfolio: &Portfolio,
    scratch: &Path,
) -> Result<Value, QqlError> {
    run_all(view, settings, portfolio, scratch, false).map(|(result, _)| result)
}

/// [`run`], and the series the result page draws (docs/spec/qql.md §5): per run, per
/// window, the equity at each session's valuation over the initial cash. They are not part
/// of the result (nor of its digest), so the AI is not handed them.
pub fn run_with_series(
    view: &mut View,
    settings: Option<&Settings>,
    portfolio: &Portfolio,
    scratch: &Path,
) -> Result<(Value, Value), QqlError> {
    run_all(view, settings, portfolio, scratch, true)
        .map(|(result, series)| (result, series.expect("series were asked for")))
}

/// What one window of a saved `portfolio` result was run with, to run it again as a
/// stand-alone Preview whose records the detail views read (docs/spec/qql.md §5).
pub struct WindowPreview {
    /// The definition, with the run's limits on the positions in place of its own.
    pub definition: Definition,
    pub parameters: Vec<(String, ParamValue)>,
    pub request: PreviewRequest,
    /// The run's label (`initial_cash`, `settings`, `max_positions`, `labels`).
    pub label: Value,
}

/// The `window`-th window of the `run`-th run of `portfolio` as a stand-alone Preview
/// request: the same definition, parameters, Settings, cash, costs and days the run used
/// (the Settings of the query, or `settings`, the ones the run was made under). Each window
/// of a run is bit-identical to this Preview.
pub fn window_preview(
    view: &View,
    settings: Option<&Settings>,
    portfolio: &Portfolio,
    run: usize,
    window: usize,
) -> Result<WindowPreview, QqlError> {
    let (runs, _) = make_runs(portfolio, settings)?;
    let calendar = calendar_sessions(view);
    let spans = windows(portfolio, &calendar);
    let (Some(r), Some(span)) = (runs.get(run), spans.get(window)) else {
        return Err(QqlError::new(
            "QQL_INVALID_QUERY",
            format!(
                "流し方 {run}・窓 {window} はありません（流し方 {}本、窓 {}本。番号は0から）",
                runs.len(),
                spans.len()
            ),
        ));
    };
    let set = &portfolio.sets[r.set];
    let mut definition = set.definition.clone();
    let mut holding = Holding::default();
    if let Some(allocation) = r.allocation {
        definition.exit1_ratio = allocation.exit1_ratio;
        holding = Holding {
            max_positions: allocation.max_positions,
            position_budget: allocation.position_budget,
            add_buy: allocation.add_buy,
            reserve_ratio: allocation.reserve_ratio,
            account: Default::default(),
        };
    }
    Ok(WindowPreview {
        definition,
        parameters: set.values.iter().map(|(n, v)| (n.clone(), *v)).collect(),
        request: PreviewRequest {
            holding,
            from: calendar[span.start],
            to: calendar[span.end - 1],
            initial_cash: r.cash,
            costs: portfolio.costs,
            settings: r.settings,
            sizing: qrp_strategy::providers::TACHIBANA,
            provider: portfolio.provider,
            record_volume: false,
        },
        label: r.label(),
    })
}

fn run_all(
    view: &mut View,
    settings: Option<&Settings>,
    portfolio: &Portfolio,
    scratch: &Path,
    series: bool,
) -> Result<(Value, Option<Value>), QqlError> {
    let (runs, groups) = make_runs(portfolio, settings)?;
    let calendar = calendar_sessions(view);
    let spans = windows(portfolio, &calendar);
    if spans.is_empty() {
        let first = calendar.partition_point(|d| *d < portfolio.from);
        let end = calendar.partition_point(|d| *d <= portfolio.to);
        let held = end.saturating_sub(first);
        let start = match portfolio.step {
            Some(_) => "期間の最初の営業日",
            None => "期間の中の、月の最初の営業日",
        };
        let Some(sessions) = portfolio.sessions else {
            return Err(QqlError::new(
                "INVALID_RANGE",
                "期間に営業日がありません（データのある期間にしてください）",
            ));
        };
        return Err(QqlError::new(
            "INVALID_RANGE",
            format!(
                "期間に収まる窓がありません。期間の営業日は{held}日で、窓は{start}から{}営業日ぶん要ります。期間を延ばすか、windows.sessions を短くしてください。期間全体を1回で流すなら windows を書きません",
                sessions,
            ),
        ));
    }
    let total = spans.len() * runs.len();
    if total > MAX_RUNS {
        return Err(QqlError::new(
            "QQL_LIMIT_EXCEEDED",
            format!("窓×流し方が{total}本です（{MAX_RUNS}本まで）"),
        ));
    }
    let levels = groups
        .iter()
        .map(|(s, restriction)| benchmark::levels(view, Some(s), *restriction))
        .collect::<Result<Vec<_>, _>>()?;
    let result = run_in(
        view, portfolio, &runs, &calendar, &spans, &levels, scratch, series,
    );
    let _ = fs::remove_dir_all(scratch);
    result
}

/// What a group of runs shares: the Settings the candidates are qualified under and the
/// Strategy's market divisions and price band (the benchmarks are theirs).
type BenchmarkGroup = (Settings, Restriction);

/// The runs of `portfolio` under the Service's `settings`, and the different Settings they
/// are qualified under (the `group` of a run).
fn make_runs(
    portfolio: &Portfolio,
    settings: Option<&Settings>,
) -> Result<(Vec<Run>, Vec<BenchmarkGroup>), QqlError> {
    let mut groups: Vec<BenchmarkGroup> = Vec::new();
    let mut runs = Vec::with_capacity(portfolio.runs.len());
    for spec in &portfolio.runs {
        let settings = match (spec.settings, settings) {
            (Some(own), _) => own,
            (None, Some(service)) => Settings {
                minimum_purchasable_lots: spec.lots.unwrap_or(service.minimum_purchasable_lots),
                ..*service
            },
            (None, None) => {
                return Err(QqlError::new(
                    "SETTINGS_REQUIRED",
                    "portfolio には買付対象の条件（Settings）が必要です",
                ));
            }
        };
        // The benchmarks are those of the Strategy's markets and price band.
        let key = (settings, portfolio.sets[spec.set].definition.restriction());
        let group = match groups.iter().position(|g| *g == key) {
            Some(group) => group,
            None => {
                groups.push(key);
                groups.len() - 1
            }
        };
        runs.push(Run {
            set: spec.set,
            labels: spec.labels.clone(),
            settings,
            group,
            allocation: spec.allocation,
            max_positions: spec.max_positions,
            position_budget: spec.position_budget,
            cash: spec.cash,
        });
    }
    Ok((runs, groups))
}

/// One way of running the windows: a definition with its binding, a Settings (`group`), the
/// limits on the positions (`allocation`: in place of the definition's; `max_positions`: the
/// one in force) and a cash.
struct Run {
    set: usize,
    /// Per axis of `vary`: the label of this run.
    labels: Map<String, Value>,
    settings: Settings,
    group: usize,
    allocation: Option<Allocation>,
    max_positions: Option<u32>,
    position_budget: Option<u64>,
    cash: Decimal,
}

impl Run {
    fn label(&self) -> Value {
        let mut label = json!({
            "initial_cash": self.cash.to_string(),
            "settings": settings_json(&self.settings),
            "max_positions": self.max_positions,
        });
        if let Some(budget) = self.position_budget {
            label["position_budget"] = json!(budget);
        }
        if !self.labels.is_empty() {
            label["labels"] = Value::Object(self.labels.clone());
        }
        label
    }
}

/// Why the data refuses `set` from `from`, found without evaluating (the same grid as the
/// evaluation's), so that the other runs go on.
fn history_refusal(view: &View, set: &ParameterSet, from: Date) -> Option<QqlError> {
    view.daily_market_coverage()?;
    let bound: Vec<(&str, ParamValue)> = set.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    match qrp_strategy::earliest_from(view, &set.definition, &bound) {
        Ok(Some(day)) if day <= from => None,
        Ok(Some(day)) => Some(
            QqlError::new(
                "DSL_INSUFFICIENT_HISTORY",
                format!(
                    "暦の先頭より前の履歴が必要な式です。最初の窓の開始日 {from} を {day} 以後にしてください"
                ),
            )
            .with_earliest_from(Some(day)),
        ),
        Ok(None) => Some(
            QqlError::new(
                "DSL_INSUFFICIENT_HISTORY",
                "暦の先頭より前の履歴が必要な式です。期間または `start` を後ろにしてください",
            )
            .with_earliest_from(None),
        ),
        Err(error) => Some(QqlError::new(error.code, error.message)),
    }
}

/// The plan of `portfolio` under the Service's `settings`, without evaluating anything
/// (docs/spec/qql.md §2.7, `explain`).
pub fn explain(
    view: &View,
    settings: Option<&Settings>,
    portfolio: &Portfolio,
) -> Result<Value, QqlError> {
    let (runs, _) = make_runs(portfolio, settings)?;
    let calendar = calendar_sessions(view);
    let spans = windows(portfolio, &calendar);
    let total = spans.len() * runs.len();
    let from = spans.first().map(|s| calendar[s.start]);
    let refusals: Vec<Option<QqlError>> = portfolio
        .sets
        .iter()
        .map(|set| from.and_then(|from| history_refusal(view, set, from)))
        .collect();
    let refused: Vec<Value> = runs
        .iter()
        .enumerate()
        .filter_map(|(r, run)| {
            refusals[run.set].as_ref().map(|e| {
                let mut refusal =
                    json!({"run": r, "labels": run.labels, "code": e.code, "message": e.message});
                if let Some(day) = &e.earliest_from {
                    refusal["earliest_from"] = json!(day);
                }
                refusal
            })
        })
        .collect();
    let strategies: Vec<qrp_strategy::Strategy> = portfolio
        .sets
        .iter()
        .filter_map(|set| {
            let bound: Vec<(&str, ParamValue)> =
                set.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
            qrp_strategy::Strategy::compile(&set.definition, &bound).ok()
        })
        .collect();
    let columns: Vec<Vec<qrp_strategy::Column<'_>>> =
        strategies.iter().map(|s| s.columns()).collect();
    let nodes: usize = columns
        .iter()
        .map(|c| qrp_dsl::plan_nodes(&c.iter().map(|c| c.program).collect::<Vec<_>>()))
        .sum();
    let all: Vec<&qrp_dsl::Program> = columns.iter().flatten().map(|c| c.program).collect();
    let evaluated = qrp_dsl::plan_nodes(&all);
    let axes: Vec<String> = portfolio
        .axes
        .iter()
        .map(|axis| {
            let mut options: Vec<String> = runs
                .iter()
                .map(|run| run.labels[axis].to_string())
                .collect();
            options.sort();
            options.dedup();
            let average = if portfolio.average.contains(axis) {
                "（平均）"
            } else {
                ""
            };
            format!("{axis} {}通り{average}", options.len())
        })
        .collect();
    let mut text = Vec::new();
    text.push(if axes.is_empty() {
        "流し方は1つ".to_owned()
    } else {
        format!("{} = {}通り", axes.join(" × "), runs.len())
    });
    text.push(format!(
        "窓{}本 × {}通り = {total}本（上限 {MAX_RUNS}本）",
        spans.len(),
        runs.len()
    ));
    text.push(format!(
        "式のノード {nodes}個を {evaluated}個にまとめて評価する（定義と parameter の組 {}通り）",
        portfolio.sets.len()
    ));
    if !portfolio.by.is_empty() {
        text.push(format!("{} で分ける", portfolio.by.join("・")));
    }
    if let Some(baseline) = &portfolio.baseline {
        text.push(format!("基準 {}", Value::Object(baseline.clone())));
    }
    text.push(format!("拒否される流し方: {}本", refused.len()));
    if total > MAX_RUNS {
        text.push("窓×流し方が上限を超えるので、この問い合わせは拒否されます".to_owned());
    }
    Ok(json!({
        "plan": {
            "runs": runs.len(),
            "sets": portfolio.sets.len(),
            "windows": spans.len(),
            "window_runs": total,
            "limit": MAX_RUNS,
            "nodes": nodes,
            "evaluated_nodes": evaluated,
            "refused": refused,
        },
        "text": text.join("\n"),
    }))
}

/// `values` at `windows`, the unknown ones and the windows it does not have left out.
fn at_windows(values: &[f64], windows: &[usize]) -> Vec<f64> {
    windows
        .iter()
        .filter_map(|w| values.get(*w).copied())
        .collect()
}

/// The median of the finite `values`; NaN without any.
fn median_of(values: &[f64]) -> f64 {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return f64::NAN;
    }
    sorted.sort_by(f64::total_cmp);
    quantile(&sorted, 0.5)
}

/// The mean of `values` key by key over the keys of any of them: a number where every one of
/// them has a number, null otherwise; only the objects' keys and numbers are read.
fn mean_of(values: &[&Value]) -> Value {
    match values.first() {
        Some(Value::Object(_)) => {
            let mut keys: Vec<&String> = values
                .iter()
                .filter_map(|v| v.as_object())
                .flat_map(|o| o.keys())
                .collect();
            keys.sort();
            keys.dedup();
            Value::Object(
                keys.into_iter()
                    .map(|key| {
                        let inner: Vec<&Value> = values.iter().map(|v| &v[key.as_str()]).collect();
                        (key.clone(), mean_of(&inner))
                    })
                    .collect(),
            )
        }
        Some(Value::Number(_)) | Some(Value::Null) => {
            let numbers: Option<Vec<f64>> = values.iter().map(|v| v.as_f64()).collect();
            numbers.map_or(Value::Null, |n| {
                number(n.iter().sum::<f64>() / n.len() as f64)
            })
        }
        _ => Value::Null,
    }
}

/// Per run, per window, what its groups are made from (empty for a refused run).
struct RunValues<'a> {
    returns: &'a [Vec<f64>],
    drawdowns: &'a [Vec<f64>],
    sells: &'a [Vec<f64>],
    win_rates: &'a [Vec<f64>],
}

impl RunValues<'_> {
    /// The run's distributions over `windows`.
    fn metrics(&self, r: usize, windows: &[usize]) -> Value {
        json!({
            "total_return": distribution(&at_windows(&self.returns[r], windows)),
            "maximum_drawdown": distribution(&at_windows(&self.drawdowns[r], windows)),
            "sells": distribution(&at_windows(&self.sells[r], windows)),
            "trade_win_rate": distribution(&at_windows(&self.win_rates[r], windows)),
        })
    }

    /// Group `runs` against the group `base` over `windows`: per window both averaged over
    /// their runs, and the medians averaged as `metrics` averages them.
    fn diff(&self, runs: &[usize], base: &[usize], windows: &[usize]) -> Value {
        let mean_at = |runs: &[usize], w: usize| {
            runs.iter().map(|r| self.returns[*r][w]).sum::<f64>() / runs.len() as f64
        };
        let differences: Vec<f64> = windows
            .iter()
            .map(|w| mean_at(runs, *w) - mean_at(base, *w))
            .filter(|d| d.is_finite())
            .collect();
        let medians = |runs: &[usize]| {
            runs.iter()
                .map(|r| median_of(&at_windows(&self.returns[*r], windows)))
                .sum::<f64>()
                / runs.len() as f64
        };
        json!({
            "median_of_differences": number(median_of(&differences)),
            "difference_of_medians": number(medians(runs) - medians(base)),
            "beats_baseline": share(
                differences.iter().filter(|d| **d > 0.0).count(),
                differences.len(),
            ),
        })
    }

    /// The metrics of the group `runs` over `windows`: the runs' means, and with `range` the
    /// runs' lowest and highest median of the return.
    fn group(&self, runs: &[usize], windows: &[usize], range: bool) -> Value {
        let each: Vec<Value> = runs.iter().map(|r| self.metrics(*r, windows)).collect();
        let mut metrics = mean_of(&each.iter().collect::<Vec<_>>());
        if range {
            let medians: Vec<f64> = runs
                .iter()
                .map(|r| median_of(&at_windows(&self.returns[*r], windows)))
                .collect();
            let (low, high) = medians
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), m| {
                    (low.min(*m), high.max(*m))
                });
            metrics["total_return"]["median_range"] = json!([number(low), number(high)]);
        }
        metrics
    }
}

/// The result's `groups` (docs/spec/qql.md §2.7): the runs by their labels on the axes not
/// averaged, each with the runs' means, the windows' divisions and the difference from the
/// baseline. A group with a refused run has no values: its other runs do not stand for it.
#[allow(clippy::too_many_arguments)]
fn groups_json(
    portfolio: &Portfolio,
    runs: &[Run],
    out_runs: &[Value],
    refused: &[Option<QqlError>],
    values: &RunValues<'_>,
    spans: &[std::ops::Range<usize>],
    calendar: &[Date],
) -> Value {
    let key = |run: &Run| -> Map<String, Value> {
        run.labels
            .iter()
            .filter(|(axis, _)| !portfolio.average.contains(axis))
            .map(|(axis, label)| (axis.clone(), label.clone()))
            .collect()
    };
    let mut groups: Vec<(Map<String, Value>, Vec<usize>)> = Vec::new();
    for (r, run) in runs.iter().enumerate() {
        let labels = key(run);
        match groups.iter_mut().find(|(l, _)| *l == labels) {
            Some((_, members)) => members.push(r),
            None => groups.push((labels, vec![r])),
        }
    }
    let usable = |members: &[usize]| members.iter().all(|r| refused[*r].is_none());
    let base = portfolio.baseline.as_ref().and_then(|baseline| {
        groups
            .iter()
            .find(|(labels, _)| labels == baseline)
            .map(|(_, members)| members.as_slice())
            .filter(|members| usable(members))
    });
    let all: Vec<usize> = (0..spans.len()).collect();
    let mut divisions: Vec<(String, std::collections::BTreeMap<String, Vec<usize>>)> = Vec::new();
    for by in &portfolio.by {
        let mut buckets: std::collections::BTreeMap<String, Vec<usize>> = Default::default();
        if by == "part" {
            buckets.insert("learn".into(), Vec::new());
            buckets.insert("test".into(), Vec::new());
            buckets.insert("across".into(), Vec::new());
        }
        for (w, span) in spans.iter().enumerate() {
            let name = match (by.as_str(), portfolio.split) {
                ("part", Some(at)) if calendar[span.end - 1] < at => "learn".to_owned(),
                ("part", Some(at)) if calendar[span.start] >= at => "test".to_owned(),
                ("part", _) => "across".to_owned(),
                _ => calendar[span.start].ymd().0.to_string(),
            };
            buckets.entry(name).or_default().push(w);
        }
        divisions.push((by.clone(), buckets));
    }
    let range = !portfolio.average.is_empty();
    let groups: Vec<Value> = groups
        .iter()
        .map(|(labels, members)| {
            let refusals: Vec<Value> = members
                .iter()
                .filter_map(|r| {
                    refused[*r].as_ref().map(|e| {
                        let mut refusal = json!({"run": r, "labels": runs[*r].labels, "code": e.code, "message": e.message});
                        if let Some(day) = &e.earliest_from {
                            refusal["earliest_from"] = json!(day);
                        }
                        refusal
                    })
                })
                .collect();
            let mut group = json!({"labels": labels, "runs": members, "refused": refusals});
            if !usable(members) {
                group["metrics"] = Value::Null;
                group["by"] = Value::Null;
                group["diff"] = Value::Null;
                return group;
            }
            // The whole windows' means come from the runs, which also have the capital's use
            // and the benchmarks they beat.
            let read: Vec<&Value> = members.iter().map(|r| &out_runs[*r]).collect();
            let mut metrics = Map::new();
            for name in [
                "total_return",
                "maximum_drawdown",
                "sells",
                "trade_win_rate",
                "budget_capw_return",
                "beats",
                "capital_use",
            ] {
                let inner: Vec<&Value> = read.iter().map(|v| &v[name]).collect();
                metrics.insert(name.to_owned(), mean_of(&inner));
            }
            let mut metrics = Value::Object(metrics);
            if range {
                metrics["total_return"]["median_range"] =
                    values.group(members, &all, true)["total_return"]["median_range"].clone();
            }
            group["metrics"] = metrics;
            if let Some(base) = base {
                group["diff"] = values.diff(members, base, &all);
            }
            if !divisions.is_empty() {
                let mut by = Map::new();
                for (name, buckets) in &divisions {
                    let parts: Map<String, Value> = buckets
                        .iter()
                        .map(|(bucket, windows)| {
                            let mut one = json!({
                                "windows": windows.len(),
                                "metrics": values.group(members, windows, range),
                            });
                            if let Some(base) = base {
                                one["diff"] = values.diff(members, base, windows);
                            }
                            (bucket.clone(), one)
                        })
                        .collect();
                    by.insert(name.clone(), Value::Object(parts));
                }
                group["by"] = Value::Object(by);
            }
            group
        })
        .collect();
    Value::Array(groups)
}

/// The sections `select` can name besides the groups' metrics.
const SECTIONS: [&str; 5] = ["runs", "rows", "split", "compare", "deflated"];

/// The first names of the metrics' paths `select` can name.
const METRICS: [&str; 7] = [
    "total_return",
    "maximum_drawdown",
    "sells",
    "trade_win_rate",
    "budget_capw_return",
    "beats",
    "capital_use",
];

/// The statistics of a distribution.
const STATISTICS: [&str; 10] = [
    "count", "mean", "min", "p05", "p25", "median", "p75", "p95", "max", "positive",
];

/// Whether `path` names a value of the groups' metrics, or all of one of them.
fn is_metric(path: &str) -> bool {
    let names: Vec<&str> = path.split('.').collect();
    let stat = |name: &str| STATISTICS.contains(&name);
    match names.as_slice() {
        [first] => METRICS.contains(first),
        ["total_return", "median_range"] => true,
        [
            "total_return" | "maximum_drawdown" | "sells" | "trade_win_rate" | "budget_capw_return",
            s,
        ] => stat(s),
        ["beats", "mkt_capw_return" | "budget_capw_return"] => true,
        [
            "capital_use",
            "cash_ratio_mean" | "top_weight_max" | "insufficient_cash_share",
        ] => true,
        [
            "capital_use",
            "cash_ratio_mean" | "top_weight_max" | "insufficient_cash_share",
            s,
        ] => stat(s),
        _ => false,
    }
}

fn check_select(select: &Value) -> Result<(), QqlError> {
    let items = match select {
        Value::Null => return Ok(()),
        Value::Array(items) => items,
        _ => return Err(invalid("select は文字列の配列です")),
    };
    for item in items {
        let Some(path) = item.as_str() else {
            return Err(invalid("select は文字列の配列です"));
        };
        if path != "*" && !SECTIONS.contains(&path) && !is_metric(path) {
            return Err(invalid(format!(
                "select の `{path}` はありません（*、{}、または {} から始まる指標の路。分布は .median などの統計まで書きます）",
                SECTIONS.join("・"),
                METRICS.join("・")
            )));
        }
    }
    Ok(())
}

/// `metrics` with only the values at `paths` (a median brings its range).
fn prune(metrics: &Value, paths: &[&str]) -> Value {
    if !metrics.is_object() || paths.is_empty() {
        return metrics.clone();
    }
    let mut out = json!({});
    for path in paths {
        let mut names: Vec<&str> = path.split('.').collect();
        let mut one = |names: &[&str]| {
            let mut from = metrics;
            let mut to = &mut out;
            for name in names {
                from = &from[*name];
                to = &mut to[*name];
            }
            if !from.is_null() {
                *to = from.clone();
            }
        };
        one(&names);
        if names.last() == Some(&"median") {
            *names.last_mut().expect("a name") = "median_range";
            one(&names);
        }
    }
    out
}

/// What a run answers of `result` (everything is computed and in its digest either way):
/// the query's `select`; without it the groups and the benchmarks, and what was asked for
/// with `compare`.
pub fn selected(result: &Value, select: &Value) -> Value {
    let items: Vec<&str> = select
        .as_array()
        .map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect());
    if items.contains(&"*") {
        return result.clone();
    }
    let paths: Vec<&str> = items
        .iter()
        .copied()
        .filter(|i| !SECTIONS.contains(i))
        .collect();
    let mut out = Map::new();
    let mut omitted = Vec::new();
    for (name, value) in result.as_object().into_iter().flatten() {
        match name.as_str() {
            "groups" => {
                let mut groups = value.clone();
                for group in groups.as_array_mut().into_iter().flatten() {
                    group["metrics"] = prune(&group["metrics"], &paths);
                    let by = group.get_mut("by").and_then(Value::as_object_mut);
                    for division in by.into_iter().flat_map(|by| by.values_mut()) {
                        for bucket in division
                            .as_object_mut()
                            .into_iter()
                            .flat_map(|d| d.values_mut())
                        {
                            bucket["metrics"] = prune(&bucket["metrics"], &paths);
                        }
                    }
                }
                out.insert(name.clone(), groups);
            }
            "runs" | "rows" | "split" | "deflated" if !items.contains(&name.as_str()) => {
                omitted.push(name.clone());
            }
            // Asked for with `compare`: left out only by a `select` that does not name it.
            "compare" if !items.is_empty() && !items.contains(&"compare") => {
                omitted.push(name.clone());
            }
            _ => {
                out.insert(name.clone(), value.clone());
            }
        }
    }
    out.insert("omitted".into(), json!(omitted));
    Value::Object(out)
}
#[allow(clippy::too_many_arguments)]
fn run_in(
    view: &View,
    portfolio: &Portfolio,
    runs: &[Run],
    calendar: &[Date],
    spans: &[std::ops::Range<usize>],
    levels: &[benchmark::Levels],
    scratch: &Path,
    series: bool,
) -> Result<(Value, Option<Value>), QqlError> {
    let from = calendar[spans[0].start];
    let to = calendar[spans.iter().map(|s| s.end).max().expect("a window") - 1];
    let areas: Vec<Vec<std::path::PathBuf>> = (0..runs.len())
        .map(|r| {
            (0..spans.len())
                .map(|w| scratch.join(format!("{r}-{w}")))
                .collect()
        })
        .collect();
    // Per run, per window: what the day loop gives of its curve.
    let values: Vec<Vec<OnceLock<WindowValues>>> = runs
        .iter()
        .map(|_| spans.iter().map(|_| OnceLock::new()).collect())
        .collect();
    // What the data refuses is found first: those runs have no values, the others go on.
    let refusals: Vec<Option<QqlError>> = portfolio
        .sets
        .iter()
        .map(|set| history_refusal(view, set, from))
        .collect();
    // Per set the data takes: its windows, run by run.
    let mut windows: Vec<Vec<PreviewWindow<'_>>> = vec![Vec::new(); portfolio.sets.len()];
    for (r, run) in runs.iter().enumerate() {
        if refusals[run.set].is_some() {
            continue;
        }
        for (w, span) in spans.iter().enumerate() {
            windows[run.set].push(PreviewWindow {
                from: calendar[span.start],
                to: calendar[span.end - 1],
                initial_cash: run.cash,
                settings: run.settings,
                allocation: run.allocation,
                area: &areas[r][w],
                records: if portfolio.compare {
                    WindowRecords::ValuesAndAll(&values[r][w])
                } else {
                    WindowRecords::ValuesWithoutCells(&values[r][w])
                },
            });
        }
    }
    let live: Vec<usize> = (0..portfolio.sets.len())
        .filter(|k| refusals[*k].is_none() && !windows[*k].is_empty())
        .collect();
    let Some(first) = runs.iter().find(|run| refusals[run.set].is_none()) else {
        let first = refusals.into_iter().flatten().next().expect("a refusal");
        return Err(first);
    };
    // Every set's roles in one evaluation (the nodes the sets share computed once), each set
    // in its own directory, removed once the windows are run.
    let request = PreviewRequest {
        holding: Default::default(),
        from,
        to,
        initial_cash: first.cash,
        costs: portfolio.costs,
        settings: first.settings,
        sizing: qrp_strategy::providers::TACHIBANA,
        provider: portfolio.provider,
        record_volume: false,
    };
    let parameters: Vec<Vec<(&str, ParamValue)>> = portfolio
        .sets
        .iter()
        .map(|set| set.values.iter().map(|(n, v)| (n.as_str(), *v)).collect())
        .collect();
    let roles: Vec<std::path::PathBuf> = (0..portfolio.sets.len())
        .map(|k| scratch.join(format!("roles-{k}")))
        .collect();
    let sets: Vec<WindowSet<'_>> = live
        .iter()
        .map(|k| WindowSet {
            definition: &portfolio.sets[*k].definition,
            parameters: &parameters[*k],
            area: &roles[*k],
            windows: &windows[*k],
        })
        .collect();
    // Per set, the results of its windows in the order they were pushed.
    let mut results: Vec<std::vec::IntoIter<_>> = (0..portfolio.sets.len())
        .map(|_| Vec::new().into_iter())
        .collect();
    for (k, set) in
        live.iter().zip(
            preview_window_sets(view, &sets, &request).map_err(|(k, e)| {
                let labels = runs
                    .iter()
                    .find(|run| run.set == live[k])
                    .map(|run| run.labels.clone())
                    .unwrap_or_default();
                let at = if labels.is_empty() {
                    String::new()
                } else {
                    format!("vary {}: ", Value::Object(labels))
                };
                QqlError::new(e.code, format!("{at}{}", e.message))
            })?,
        )
    {
        results[*k] = set.into_iter();
    }
    for roles in &roles {
        let _ = fs::remove_dir_all(roles);
    }
    // Per run: the summaries of its windows, or why it has none.
    let mut refused: Vec<Option<QqlError>> = Vec::with_capacity(runs.len());
    let mut summaries: Vec<Vec<Summary>> = Vec::with_capacity(runs.len());
    for run in runs {
        if let Some(refusal) = &refusals[run.set] {
            refused.push(Some(QqlError::new(refusal.code, refusal.message.clone())));
            summaries.push(Vec::new());
            continue;
        }
        let mut row = Vec::with_capacity(spans.len());
        let mut failed = None;
        for span in spans {
            match results[run.set].next().expect("one result per window") {
                Ok(summary) => row.push(summary),
                Err(e) if failed.is_none() => {
                    failed = Some(QqlError::new(
                        e.code,
                        format!(
                            "{} の窓 {}〜: {}",
                            run.label(),
                            calendar[span.start],
                            e.message
                        ),
                    ));
                }
                Err(_) => {}
            }
        }
        if failed.is_some() {
            row.clear();
        }
        refused.push(failed);
        summaries.push(row);
    }
    if summaries.iter().all(Vec::is_empty) {
        return Err(refused.into_iter().flatten().next().expect("a refused run"));
    }
    let benchmarks = [
        ("mkt_capw_return", Benchmark::MarketCapw),
        ("budget_capw_return", Benchmark::BudgetCapw),
    ];
    // Per Settings, per benchmark, per window: its return over the window.
    let bench_values: Vec<Vec<Vec<f64>>> = levels
        .iter()
        .map(|levels| {
            benchmarks
                .iter()
                .map(|(_, b)| {
                    spans
                        .iter()
                        .map(|span| {
                            let t = levels.dates.partition_point(|d| *d < calendar[span.start]);
                            levels.ret_open(*b, t, span.len() - 1)
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    // Per run, per window: its trades, from the summary (counted in the day loop).
    let trades: Vec<Vec<Trades>> = summaries
        .iter()
        .map(|row| row.iter().map(Trades::of).collect())
        .collect();
    // Per run, per window: how the capital was used, from the window's records.
    let capital: Vec<Vec<Capital>> = summaries
        .iter()
        .zip(&values)
        .map(|(row, values)| {
            row.iter()
                .zip(values)
                .map(|(summary, values)| Capital::of(values, summary))
                .collect()
        })
        .collect();
    let per_window = |f: &dyn Fn(usize, usize) -> f64| -> Vec<Vec<f64>> {
        summaries
            .iter()
            .enumerate()
            .map(|(r, row)| (0..row.len()).map(|w| f(r, w)).collect())
            .collect()
    };
    let returns = per_window(&|r, w| summaries[r][w].result.total_return);
    let drawdowns = per_window(&|r, w| summaries[r][w].result.maximum_drawdown);
    let sells = per_window(&|r, w| trades[r][w].sells as f64);
    let win_rates = per_window(&|r, w| trades[r][w].win_rate());
    let mut out_runs = Vec::new();
    for (r, run) in runs.iter().enumerate() {
        let mut beats = Map::new();
        for ((name, _), values) in benchmarks.iter().zip(&bench_values[run.group]) {
            let known: Vec<(f64, f64)> = returns[r]
                .iter()
                .zip(values)
                .filter(|(_, b)| b.is_finite())
                .map(|(r, b)| (*r, *b))
                .collect();
            beats.insert(
                (*name).to_owned(),
                share(known.iter().filter(|(r, b)| r > b).count(), known.len()),
            );
        }
        let budget: Vec<f64> = bench_values[run.group][1]
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .collect();
        let mut entry = json!({
            "initial_cash": run.cash.to_string(),
            "settings": settings_json(&run.settings),
            "max_positions": run.max_positions,
            "budget_capw_return": distribution(&budget),
            "total_return": distribution(&returns[r]),
            "maximum_drawdown": distribution(&drawdowns[r]),
            "beats": beats,
            "sells": distribution(&sells[r]),
            "trade_win_rate": distribution(&win_rates[r]),
            "rank_corr_sells_return": number(spearman(&sells[r], &returns[r])),
            "sell_reasons": sell_reasons(&summaries[r]),
            "capital_use": Capital::runs(&capital[r]),
        });
        if let Some(budget) = run.position_budget {
            entry["position_budget"] = json!(budget);
        }
        if !run.labels.is_empty() {
            entry["labels"] = Value::Object(run.labels.clone());
        }
        if let Some(refusal) = &refused[r] {
            entry["refused"] = json!({"code": refusal.code, "message": refusal.message});
            if let Some(day) = &refusal.earliest_from {
                entry["refused"]["earliest_from"] = json!(day);
            }
        }
        let stale = summaries[r]
            .iter()
            .filter(|s| !s.unquoted_holdings.is_empty())
            .count();
        if stale > 0 {
            entry["stale_windows"] = json!(stale);
        }
        // The windows in which a holding of a delisted instrument was cashed in at its last
        // close (quantity-engine.md §4.6a).
        let settled = summaries[r]
            .iter()
            .filter(|s| !s.settlements.is_empty())
            .count();
        if settled > 0 {
            entry["settled_windows"] = json!(settled);
        }
        // Of them, the windows that end with a holding neither sold nor settled.
        let unresolved = summaries[r]
            .iter()
            .filter(|s| s.unquoted_holdings.iter().any(|h| h.unresolved))
            .count();
        if unresolved > 0 {
            entry["unresolved_windows"] = json!(unresolved);
        }
        out_runs.push(entry);
    }
    let run_values = RunValues {
        returns: &returns,
        drawdowns: &drawdowns,
        sells: &sells,
        win_rates: &win_rates,
    };
    let groups = groups_json(
        portfolio,
        runs,
        &out_runs,
        &refused,
        &run_values,
        spans,
        calendar,
    );
    let mut rows = Vec::new();
    for (w, span) in spans.iter().enumerate() {
        let mut row = Map::new();
        row.insert("from".into(), json!(calendar[span.start].to_string()));
        row.insert("to".into(), json!(calendar[span.end - 1].to_string()));
        if let Some(at) = portfolio.split {
            let part = if calendar[span.end - 1] < at {
                json!("learn")
            } else if calendar[span.start] >= at {
                json!("test")
            } else {
                Value::Null
            };
            row.insert("part".into(), part);
        }
        for ((name, _), values) in benchmarks.iter().zip(&bench_values[0]) {
            row.insert((*name).to_owned(), number(values[w]));
        }
        row.insert(
            "runs".into(),
            Value::Array(
                runs.iter()
                    .enumerate()
                    .map(|(r, run)| {
                        // A refused run has no values in any window.
                        let (Some(s), Some(t)) = (summaries[r].get(w), trades[r].get(w)) else {
                            return json!({"total_return": null});
                        };
                        let mut entry = json!({
                            "total_return": number(s.result.total_return),
                            "maximum_drawdown": number(s.result.maximum_drawdown),
                            "final_equity": number(s.result.final_equity),
                            "fills": s.counts.fills,
                            "buys": t.buys,
                            "sells": t.sells,
                            "trades": t.closed,
                            "trade_win_rate": number(t.win_rate()),
                            "mean_trade_return": number(t.mean_return()),
                            "budget_capw_return": number(bench_values[run.group][1][w]),
                        });
                        if !s.unquoted_holdings.is_empty() {
                            entry["stale_holdings"] = stale_holdings(&s.unquoted_holdings);
                        }
                        if !s.settlements.is_empty() {
                            entry["settlements"] = json!(s.settlements);
                        }
                        entry["capital_use"] = capital[r][w].json();
                        let shown =
                            s.sell_reasons.len() - usize::from(delisting_unused(&summaries[r]));
                        entry["sell_reason_trades"] = json!(
                            s.sell_reasons
                                .iter()
                                .take(shown)
                                .map(|x| x.trades)
                                .collect::<Vec<_>>()
                        );
                        entry
                    })
                    .collect(),
            ),
        );
        rows.push(Value::Object(row));
    }
    let mut out = Map::new();
    out.insert("kind".into(), json!("portfolio"));
    out.insert("windows".into(), json!(spans.len()));
    out.insert(
        "sessions".into(),
        json!(spans.iter().map(|s| s.len()).max()),
    );
    out.insert("runs".into(), Value::Array(out_runs));
    out.insert(
        "benchmarks".into(),
        Value::Object(
            benchmarks
                .iter()
                .zip(&bench_values[0])
                .map(|((name, _), values)| {
                    let known: Vec<f64> =
                        values.iter().copied().filter(|v| v.is_finite()).collect();
                    ((*name).to_owned(), distribution(&known))
                })
                .collect(),
        ),
    );
    out.insert("rows".into(), Value::Array(rows));
    out.insert("groups".into(), groups);
    if let Some(at) = portfolio.split {
        let windows: Vec<(Date, Date)> = spans
            .iter()
            .map(|s| (calendar[s.start], calendar[s.end - 1]))
            .collect();
        out.insert("split".into(), split_parts(at, runs, &windows, &returns));
    }
    if portfolio.compare {
        let ids = sorted_ids(view);
        let mut pairs = Vec::new();
        for r in 1..runs.len() {
            if refused[0].is_none() && refused[r].is_none() {
                pairs.push(compare_pair(runs, (0, r), spans, calendar, &areas, &ids)?);
            }
        }
        out.insert("compare".into(), Value::Array(pairs));
    }
    if portfolio.deflate {
        out.insert(
            "deflated".into(),
            deflated(portfolio, runs, &refused, &values, spans, calendar),
        );
    }
    let series = series.then(|| equity_series(runs, &values, &refused));
    Ok((Value::Object(out), series))
}

/// The trading days a year has, for the annual Sharpe ratio shown beside the daily one.
const DAYS_PER_YEAR: f64 = 250.0;

/// How much the best run owes to the choice among the runs (docs/spec/qql.md §2.7b): the
/// Deflated Sharpe Ratio over the daily returns of windows that do not overlap (the
/// windows are taken in order, each starting on or after the end of the one before), never
/// over windows that share their days. The runs that ran are the trials.
fn deflated(
    portfolio: &Portfolio,
    runs: &[Run],
    refused: &[Option<QqlError>],
    values: &[Vec<OnceLock<WindowValues>>],
    spans: &[std::ops::Range<usize>],
    calendar: &[Date],
) -> Value {
    let mut chosen = Vec::new();
    let mut end = 0;
    for (w, span) in spans.iter().enumerate() {
        if span.start >= end {
            chosen.push(w);
            end = span.end;
        }
    }
    let mut kept = Vec::new();
    let mut returns = Vec::new();
    for (r, run) in runs.iter().enumerate() {
        if refused[r].is_some() {
            continue;
        }
        let cash = run.cash.to_string().parse::<f64>().unwrap_or(f64::NAN);
        let mut daily = Vec::new();
        for &w in &chosen {
            let Some(window) = values[r][w].get() else {
                // A window with no values: the run has no returns to measure (null), not
                // the returns of the windows that have them.
                daily.clear();
                break;
            };
            let mut before = cash;
            for equity in &window.equity {
                daily.push(equity / before - 1.0);
                before = *equity;
            }
        }
        kept.push(r);
        returns.push(daily);
    }
    // The tries: this query's runs that ran, and the earlier ones of the same Strategy.
    let keys = portfolio.trial_keys_of(runs);
    let this: BTreeSet<&str> = kept.iter().filter_map(|&r| keys[r].as_deref()).collect();
    let before = portfolio.prior.as_ref().map_or(0, |prior| {
        prior
            .keys
            .iter()
            .filter(|key| !this.contains(key.as_str()))
            .count()
    });
    let total = this.len().max(1) + before;
    // The sample the Sharpe ratios are measured over: the windows used (their first and last
    // day). Tries are comparable only over one sample, so only those join the variance.
    let sample = sample_of(
        &chosen
            .iter()
            .map(|&w| (calendar[spans[w].start], calendar[spans[w].end - 1]))
            .collect::<Vec<_>>(),
    );
    let mut earlier: BTreeMap<&str, f64> = BTreeMap::new();
    if let Some(prior) = &portfolio.prior {
        for e in &prior.sharpes {
            if e.sample == sample && !this.contains(e.trial.as_str()) {
                earlier.insert(e.trial.as_str(), e.sharpe);
            }
        }
    }
    let earlier_sharpes: Vec<f64> = earlier.values().copied().collect();
    let found = multiple_testing::deflate(&returns, total, &earlier_sharpes);
    let annual = DAYS_PER_YEAR.sqrt();
    let label = |r: usize| Value::Object(runs[r].labels.clone());
    let out_runs: Vec<Value> = kept
        .iter()
        .zip(&found.runs)
        .map(|(&r, m)| {
            json!({
                "labels": label(r),
                "trial": keys[r],
                "sharpe_daily": number(m.map_or(f64::NAN, |m| m.sharpe)),
                "sharpe_annual": number(m.map_or(f64::NAN, |m| m.sharpe * annual)),
                "skew": number(m.map_or(f64::NAN, |m| m.skew)),
                "kurtosis": number(m.map_or(f64::NAN, |m| m.kurtosis)),
            })
        })
        .collect();
    let best = found.best.map(|b| {
        json!({
            "run": kept[b.run],
            "labels": label(kept[b.run]),
            "sharpe_daily": number(b.sharpe),
            "sharpe_annual": number(b.sharpe * annual),
            "psr": number(b.psr.unwrap_or(f64::NAN)),
            "sr0_daily": number(b.sr0.unwrap_or(f64::NAN)),
            "dsr": number(b.dsr.unwrap_or(f64::NAN)),
        })
    });
    // Tries that could not be counted make the number of tries unknown: the chance level
    // would be understated, so the DSR is not given (the PSR does not depend on it).
    let incomplete = portfolio
        .prior
        .as_ref()
        .is_some_and(|prior| prior.lines_unreadable > 0);
    let best = best.map(|mut best| {
        if incomplete {
            best["sr0_daily"] = Value::Null;
            best["dsr"] = Value::Null;
            best["dsr_unavailable"] = json!(
                "履歴に数えられなかった行があり、試した数が分かりません（trials.lines_unreadable）"
            );
        }
        best
    });
    let mut trials = json!({"this_query": this.len(), "prior": before, "total": total});
    if let Some(prior) = &portfolio.prior {
        trials["family"] = json!(prior.family);
        trials["lines_read"] = json!(prior.lines_read);
        trials["lines_unreadable"] = json!(prior.lines_unreadable);
        trials["complete"] = json!(prior.lines_unreadable == 0);
        trials["sharpes_from_history"] = json!(earlier_sharpes.len());
    }
    json!({
        "days": found.days,
        "windows_used": chosen.len(),
        "windows_skipped": spans.len() - chosen.len(),
        "trials": trials,
        "runs": out_runs,
        "best": best,
        "sr_variance_source": match found.variance_source {
            multiple_testing::VarianceSource::Runs => "runs",
            multiple_testing::VarianceSource::RunsAndHistory => "runs_and_history",
            multiple_testing::VarianceSource::Unavailable => "unavailable",
        },
        "sr_variance_n": found.variance_n,
        "sample": sample,
    })
}

/// What a sample of windows is called: the SHA-256 of their first and last days. Sharpe ratios
/// are comparable (their variance is one among tries) only over one sample.
pub fn sample_of(windows: &[(Date, Date)]) -> String {
    let text: Vec<[String; 2]> = windows
        .iter()
        .map(|(from, to)| [from.to_string(), to.to_string()])
        .collect();
    hex(&Sha256::digest(json!(text).to_string().as_bytes()))
}

/// The most curves of one run in the series (the windows evenly spaced, first and last
/// included).
pub const SERIES_CURVES: usize = 100;

/// The most sessions of one curve or band in the series (evenly spaced, the first and the
/// last session included).
pub const SERIES_POINTS: usize = 250;

/// Indices `0..n` thinned to at most `most`, evenly spaced, the first and the last kept.
fn thin(n: usize, most: usize) -> Vec<usize> {
    if n <= most {
        return (0..n).collect();
    }
    (0..most)
        .map(|i| (i * (n - 1) + (most - 1) / 2) / (most - 1))
        .collect()
}

/// Per run, the equity at each valuation over the run's initial cash (rounded to 5
/// decimals): `at` (the sessions drawn, counted from each window's first, at most
/// [`SERIES_POINTS`]), `band` (at those sessions, the median, p05 and p95 over every window
/// that has the session) and `curves` (at most [`SERIES_CURVES`] windows: `window`, its
/// index in `rows`, and its `values` at `at`, null past its last session).
fn equity_series(
    runs: &[Run],
    values: &[Vec<OnceLock<WindowValues>>],
    refused: &[Option<QqlError>],
) -> Value {
    let round = |v: f64| number((v * 1e5).round() / 1e5);
    let mut out = Vec::with_capacity(runs.len());
    for ((run, values), refused) in runs.iter().zip(values).zip(refused) {
        let cash = run.cash.to_string().parse::<f64>().unwrap_or(f64::NAN);
        // A refused run has none, whichever of its windows ran before the refusal.
        let windows: Vec<Vec<f64>> = values
            .iter()
            .filter(|_| refused.is_none())
            .filter_map(|v| v.get())
            .map(|v| v.equity.iter().map(|equity| equity / cash).collect())
            .collect();
        let sessions = windows.iter().map(Vec::len).max().unwrap_or(0);
        let at = thin(sessions, SERIES_POINTS);
        let (mut median, mut p05, mut p95) = (Vec::new(), Vec::new(), Vec::new());
        let mut column = Vec::with_capacity(windows.len());
        for &t in &at {
            column.clear();
            column.extend(
                windows
                    .iter()
                    .filter_map(|w| w.get(t))
                    .filter(|v| v.is_finite()),
            );
            column.sort_by(f64::total_cmp);
            let q = |p: f64| {
                if column.is_empty() {
                    Value::Null
                } else {
                    round(quantile(&column, p))
                }
            };
            median.push(q(0.5));
            p05.push(q(0.05));
            p95.push(q(0.95));
        }
        let curves: Vec<Value> = thin(windows.len(), SERIES_CURVES)
            .into_iter()
            .map(|w| {
                let values: Vec<Value> = at
                    .iter()
                    .map(|&t| windows[w].get(t).map_or(Value::Null, |v| round(*v)))
                    .collect();
                json!({"window": w, "values": values})
            })
            .collect();
        out.push(json!({
            "sessions": sessions,
            "at": at,
            "band": {"median": median, "p05": p05, "p95": p95},
            "curves": curves,
        }));
    }
    json!({ "equity": out })
}

/// The windows' returns of every run split at `at` into the learning part (windows ending
/// before it) and the evaluation part (windows starting on or after it; the windows across
/// it are in neither): per run the distribution in each part, and over the runs how the
/// order by the learning part's median holds in the evaluation part (the Spearman of the
/// medians, and where the best run of the learning part stands in the evaluation part).
fn split_parts(at: Date, runs: &[Run], windows: &[(Date, Date)], returns: &[Vec<f64>]) -> Value {
    let learn: Vec<usize> = (0..windows.len()).filter(|w| windows[*w].1 < at).collect();
    let test: Vec<usize> = (0..windows.len()).filter(|w| windows[*w].0 >= at).collect();
    let part = |r: usize, part: &[usize]| at_windows(&returns[r], part);
    let median = median_of;
    let mut out_runs = Vec::new();
    let (mut learn_medians, mut test_medians) = (Vec::new(), Vec::new());
    for (r, run) in runs.iter().enumerate() {
        let (l, t) = (part(r, &learn), part(r, &test));
        learn_medians.push(median(&l));
        test_medians.push(median(&t));
        let mut label = run.label();
        label["learn"] = distribution(&l);
        label["test"] = distribution(&t);
        out_runs.push(label);
    }
    // The best run of the learning part (the first of equals) and its place in the
    // evaluation part (1: the best; equals share the better place).
    let best = (0..runs.len())
        .filter(|r| learn_medians[*r].is_finite())
        .fold(None, |best: Option<usize>, r| match best {
            Some(b) if learn_medians[b] >= learn_medians[r] => Some(b),
            _ => Some(r),
        });
    let best_in_learn = best.map_or(Value::Null, |b| {
        // No place when the best learner has no evaluation (an empty part, or no window of
        // it that run): nothing says it is first.
        let place = test_medians[b].is_finite().then(|| {
            1 + test_medians
                .iter()
                .filter(|m| m.is_finite() && **m > test_medians[b])
                .count()
        });
        // Named like the runs, so that the best set reads without its index.
        let mut best = runs[b].label();
        best["run"] = json!(b);
        best["learn_median"] = number(learn_medians[b]);
        best["test_median"] = number(test_medians[b]);
        best["test_place"] = json!(place);
        best["runs"] = json!(runs.len());
        best
    });
    json!({
        "at": at.to_string(),
        "learn_windows": learn.len(),
        "test_windows": test.len(),
        "across": windows.len() - learn.len() - test.len(),
        "runs": out_runs,
        "rank_corr_medians": number(spearman(&learn_medians, &test_medians)),
        "best_in_learn": best_in_learn,
    })
}

/// The trades of one run's fills: its buys and sells, and the positions it closed (all
/// shares of an instrument sold), each with its return: the sales' proceeds less their
/// costs over the purchases' cost with theirs, minus 1.
/// A run's sells and trades by why they sold, over its windows: per reason the totals, the
/// closed trades' win rate and mean return, and the distribution of the windows' trades.
/// A window's holdings carried without a price row, the largest value first, at most
/// [`STALE_LISTED`] of them: `instrument_id`, `days`, `first`/`last` observation date,
/// `quantity`, `market_value` (at the last price: a reference, not what a sale would
/// bring) and `equity_share`. `more` counts the ones left out.
fn stale_holdings(held: &[qrp_strategy::UnquotedHolding]) -> Value {
    let mut rows: Vec<&qrp_strategy::UnquotedHolding> = held.iter().collect();
    rows.sort_by(|a, b| b.market_value.total_cmp(&a.market_value));
    let listed: Vec<Value> = rows
        .iter()
        .take(STALE_LISTED)
        .map(|h| {
            json!({
                "instrument_id": h.instrument_id,
                "days": h.days,
                "first": h.first_observation,
                "last": h.last_observation,
                "quantity": h.quantity,
                "market_value": number(h.market_value),
                "equity_share": number(h.equity_share),
                "last_price": number(h.last_price),
                "cause": h.cause,
                "unresolved": h.unresolved,
                "committed_cost": number(h.committed_cost),
                "sell_pending": h.sell_pending,
                "delisting_date": h.delisting_date,
                "announced_on": h.announced_on,
                "settlement": h.settlement,
            })
        })
        .collect();
    json!({"count": held.len(), "more": held.len().saturating_sub(STALE_LISTED), "items": listed})
}

/// How a window used its capital: from its valuations, the cash over the equity and the
/// largest holding over the equity (each averaged over the valuations, and the largest of
/// the second), and what became of its BUY signals.
struct Capital {
    cash_ratio_mean: f64,
    top_weight_mean: f64,
    top_weight_max: f64,
    buys: qrp_strategy::BuySignals,
}

impl Capital {
    fn of(values: &OnceLock<WindowValues>, summary: &Summary) -> Capital {
        let values = values.get().expect("a window run gives its values");
        let n = values.positive_valuations;
        let mean = |x: f64| if n == 0 { f64::NAN } else { x / n as f64 };
        Capital {
            cash_ratio_mean: mean(values.cash_ratio_sum),
            top_weight_mean: mean(values.top_weight_sum),
            top_weight_max: if n == 0 {
                f64::NAN
            } else {
                values.top_weight_max
            },
            buys: summary.decisions.buys.clone(),
        }
    }

    /// Of a window: the means, and the BUY signals by fate with `unbought` (the share the
    /// open could not pay for, one lot with costs: `insufficient_cash_at_open`).
    fn json(&self) -> Value {
        let b = &self.buys;
        json!({
            "cash_ratio_mean": number(self.cash_ratio_mean),
            "top_weight_mean": number(self.top_weight_mean),
            "top_weight_max": number(self.top_weight_max),
            "buy_signals": {
                "signals": b.signals,
                "filled": b.filled,
                "insufficient_cash_at_open": b.insufficient_cash_at_open,
                "no_open_price": b.no_open_price,
                "limit_day_unfilled": b.limit_day_unfilled,
                "insufficient_volume": b.insufficient_volume,
                "cancelled": b.cancelled,
                "pending": b.pending,
            },
        })
    }

    /// Of a run: the distribution over its windows of each mean, of the largest holding's
    /// largest weight, and of the share of BUY signals the cash could not pay for.
    fn runs(windows: &[Capital]) -> Value {
        let col = |f: &dyn Fn(&Capital) -> f64| -> Vec<f64> { windows.iter().map(f).collect() };
        let unbought: Vec<f64> = windows
            .iter()
            .filter(|c| c.buys.signals > 0)
            .map(|c| c.buys.insufficient_cash_at_open as f64 / c.buys.signals as f64)
            .collect();
        json!({
            "cash_ratio_mean": distribution(&col(&|c| c.cash_ratio_mean)),
            "top_weight_max": distribution(&col(&|c| c.top_weight_max)),
            "insufficient_cash_share": distribution(&unbought),
        })
    }
}

/// The most holdings a window lists in `stale_holdings`.
const STALE_LISTED: usize = 5;

/// Whether no window of a run sold for the delisting (its entry of `sell_reasons`, the
/// last, is then left out of the run's lists).
fn delisting_unused(summaries: &[Summary]) -> bool {
    summaries
        .iter()
        .all(|s| s.sell_reasons.last().is_none_or(|r| r.sells == 0))
}

fn sell_reasons(summaries: &[Summary]) -> Value {
    let Some(first) = summaries.first() else {
        return json!([]);
    };
    let shown = first.sell_reasons.len() - usize::from(delisting_unused(summaries));
    Value::Array(
        first
            .sell_reasons
            .iter()
            .enumerate()
            .take(shown)
            .map(|(k, reason)| {
                let windows = summaries.iter().map(|s| &s.sell_reasons[k]);
                let sells: u64 = windows.clone().map(|x| x.sells).sum();
                let trades: u64 = windows.clone().map(|x| x.trades).sum();
                let wins: u64 = windows.clone().map(|x| x.wins).sum();
                let returns: f64 = windows.clone().map(|x| x.trade_return_sum).sum();
                let per_window: Vec<f64> = windows.map(|x| x.trades as f64).collect();
                json!({
                    "reason": reason.reason,
                    "sells": sells,
                    "trades": trades,
                    "trade_win_rate": share(wins as usize, trades as usize),
                    "mean_trade_return": number(if trades == 0 { f64::NAN } else { returns / trades as f64 }),
                    "trades_per_window": distribution(&per_window),
                })
            })
            .collect(),
    )
}

#[derive(Default)]
struct Trades {
    buys: usize,
    sells: usize,
    closed: usize,
    wins: usize,
    returns: f64,
}

impl Trades {
    /// A window's trades from its summary: the BUY fills, and the SELL fills and the
    /// trades they closed over every reason ([`Summary::sell_reasons`]).
    fn of(summary: &Summary) -> Trades {
        let reasons = &summary.sell_reasons;
        Trades {
            buys: summary.decisions.buys.filled as usize,
            sells: reasons.iter().map(|r| r.sells as usize).sum(),
            closed: reasons.iter().map(|r| r.trades as usize).sum(),
            wins: reasons.iter().map(|r| r.wins as usize).sum(),
            returns: reasons.iter().map(|r| r.trade_return_sum).sum(),
        }
    }

    fn win_rate(&self) -> f64 {
        if self.closed == 0 {
            f64::NAN
        } else {
            self.wins as f64 / self.closed as f64
        }
    }

    fn mean_return(&self) -> f64 {
        if self.closed == 0 {
            f64::NAN
        } else {
            self.returns / self.closed as f64
        }
    }
}

/// The average ranks of `values` (1-based; ties share the mean of their ranks).
fn ranks(values: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|a, b| values[*a].total_cmp(&values[*b]));
    let mut out = vec![0.0; values.len()];
    let mut k = 0;
    while k < order.len() {
        let mut end = k + 1;
        while end < order.len() && values[order[end]] == values[order[k]] {
            end += 1;
        }
        let rank = (k + end + 1) as f64 / 2.0;
        for &i in &order[k..end] {
            out[i] = rank;
        }
        k = end;
    }
    out
}

/// Spearman's correlation of `x` and `y` over the pairs where both are finite (NaN with
/// fewer than 3 or without variation).
pub(crate) fn spearman(x: &[f64], y: &[f64]) -> f64 {
    let (x, y): (Vec<f64>, Vec<f64>) = x
        .iter()
        .zip(y)
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .map(|(a, b)| (*a, *b))
        .unzip();
    if x.len() < 3 {
        return f64::NAN;
    }
    let (rx, ry) = (ranks(&x), ranks(&y));
    let mean = (x.len() + 1) as f64 / 2.0;
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (a, b) in rx.iter().zip(&ry) {
        sxy += (a - mean) * (b - mean);
        sxx += (a - mean) * (a - mean);
        syy += (b - mean) * (b - mean);
    }
    sxy / (sxx * syy).sqrt()
}

fn sorted_ids(view: &View) -> Vec<String> {
    let mut ids: Vec<String> = view.instrument_ids().map(str::to_owned).collect();
    ids.sort_unstable();
    ids
}

pub(crate) fn number(v: f64) -> Value {
    if v.is_finite() { json!(v) } else { Value::Null }
}

pub(crate) fn share(k: usize, n: usize) -> Value {
    if n == 0 {
        Value::Null
    } else {
        json!(k as f64 / n as f64)
    }
}

/// The `q` quantile of `sorted` with linear interpolation (numpy's default).
fn quantile(sorted: &[f64], q: f64) -> f64 {
    let pos = q * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

/// The count, mean, quantiles, extremes and share above 0 of `values`.
pub(crate) fn distribution(values: &[f64]) -> Value {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return json!({"count": 0});
    }
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    json!({
        "count": n,
        "mean": sorted.iter().sum::<f64>() / n as f64,
        "min": sorted[0],
        "p05": quantile(&sorted, 0.05),
        "p25": quantile(&sorted, 0.25),
        "median": quantile(&sorted, 0.5),
        "p75": quantile(&sorted, 0.75),
        "p95": quantile(&sorted, 0.95),
        "max": sorted[n - 1],
        "positive": share(sorted.iter().filter(|v| **v > 0.0).count(), n),
    })
}

/// The fills of a run by day: per fill day, its fills as (instrument, signed shares), in
/// execution order.
fn by_day(fills: &[FillRow]) -> Vec<(Date, Vec<(&str, i64)>)> {
    let mut out: Vec<(Date, Vec<(&str, i64)>)> = Vec::new();
    for fill in fills {
        let day = Date::parse(&fill.fill_time[..10]).expect("a fill time");
        match out.last_mut() {
            Some((d, list)) if *d == day => list.push((&fill.instrument_id, fill.quantity)),
            _ => out.push((day, vec![(&fill.instrument_id, fill.quantity)])),
        }
    }
    out
}

/// Where runs `a` and `b` first part in each window: the first fill day
/// whose fills (instrument and signed shares) are not the same in both, its decision day
/// (the session before), and per run that day's buys and sells, the cash after the
/// decision day's valuation and, per instrument the two runs filled differently, its
/// shares and the decision for it. `kind` is `INSTRUMENTS` when the runs filled other
/// instruments that day (a different number of purchases `k`, a lot one run could not
/// afford), `QUANTITY` when they filled the same ones in other numbers of shares.
fn compare_pair(
    runs: &[Run],
    (a, b): (usize, usize),
    spans: &[std::ops::Range<usize>],
    calendar: &[Date],
    areas: &[Vec<std::path::PathBuf>],
    ids: &[String],
) -> Result<Value, QqlError> {
    let io =
        |e: std::io::Error| QqlError::new("QQL_INTERNAL", format!("試算の結果を読めません: {e}"));
    let mut firsts = Vec::new();
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for (w, span) in spans.iter().enumerate() {
        let open = |c: usize| PreviewArea::open(&areas[c][w]).map_err(io);
        let (area_a, area_b) = (open(a)?, open(b)?);
        let (fills_a, fills_b) = (area_a.fills().map_err(io)?, area_b.fills().map_err(io)?);
        let (days_a, days_b) = (by_day(&fills_a), by_day(&fills_b));
        let empty = Vec::new();
        let parted = (0..days_a.len().max(days_b.len())).find_map(|k| {
            match (days_a.get(k), days_b.get(k)) {
                (Some(x), Some(y)) if x == y => None,
                (Some(x), Some(y)) => Some(if x.0 <= y.0 {
                    (x.0, &x.1, if x.0 == y.0 { &y.1 } else { &empty })
                } else {
                    (y.0, &empty, &y.1)
                }),
                (Some(x), None) => Some((x.0, &x.1, &empty)),
                (None, Some(y)) => Some((y.0, &empty, &y.1)),
                (None, None) => None,
            }
        });
        let Some((fill_day, on_a, on_b)) = parted else {
            firsts.push(Value::Null);
            continue;
        };
        let days = &calendar[span.clone()];
        let decision = days.partition_point(|d| *d < fill_day).checked_sub(1);
        let quantity =
            |list: &[(&str, i64)], id: &str| list.iter().find(|(i, _)| *i == id).map(|(_, q)| *q);
        let mut instruments: Vec<&str> = on_a.iter().chain(on_b.iter()).map(|(i, _)| *i).collect();
        instruments.sort_unstable();
        instruments.dedup();
        instruments.retain(|id| quantity(on_a, id) != quantity(on_b, id));
        let same_instruments = instruments
            .iter()
            .all(|id| quantity(on_a, id).is_some() == quantity(on_b, id).is_some());
        let kind = if same_instruments {
            "QUANTITY"
        } else {
            "INSTRUMENTS"
        };
        let outcome = |area: &PreviewArea, id: &str| -> Result<Value, QqlError> {
            Ok(
                match (decision, ids.binary_search_by(|x| x.as_str().cmp(id))) {
                    (Some(d), Ok(i)) => json!(area.outcome(ids.len(), d, i).map_err(io)?),
                    _ => Value::Null,
                },
            )
        };
        let mut differences = Vec::new();
        for id in &instruments {
            differences.push(json!({
                "instrument_id": id,
                "a": {"quantity": quantity(on_a, id), "outcome": outcome(&area_a, id)?},
                "b": {"quantity": quantity(on_b, id), "outcome": outcome(&area_b, id)?},
            }));
        }
        let side = |area: &PreviewArea, list: &[(&str, i64)]| -> Result<Value, QqlError> {
            let cash = match decision {
                Some(d) => {
                    let as_of = days[d].to_string();
                    area.equity_curve()
                        .map_err(io)?
                        .iter()
                        .rev()
                        .find(|p| p.as_of[..10] <= *as_of)
                        .map(|p| p.cash)
                }
                None => None,
            };
            Ok(json!({
                "buys": list.iter().filter(|(_, q)| *q > 0).count(),
                "sells": list.iter().filter(|(_, q)| *q < 0).count(),
                "cash": cash,
            }))
        };
        *kinds.entry(kind.to_owned()).or_default() += 1;
        firsts.push(json!({
            "fill_day": fill_day.to_string(),
            "decision_day": decision.map(|d| days[d].to_string()),
            "kind": kind,
            "a": side(&area_a, on_a)?,
            "b": side(&area_b, on_b)?,
            "differences": differences,
        }));
    }
    let parted = firsts.iter().filter(|f| !f.is_null()).count();
    Ok(json!({
        "a": runs[a].label(),
        "b": runs[b].label(),
        "parted": parted,
        "kinds": kinds,
        "first": firsts,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_take_a_budget_that_follows_the_cash() {
        let of = |value: Value| settings_of(&value).map_err(|e| e.code);
        let fixed =
            of(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 5}));
        assert_eq!(fixed.unwrap().target_gross_budget_jpy, 1_000_000);
        let follows =
            of(json!({"budget_follows_cash": true, "minimum_purchasable_lots": 5})).unwrap();
        assert_eq!(follows.target_gross_budget_jpy, NO_BUDGET_CAP);
        assert_eq!(
            settings_json(&follows),
            json!({"budget_follows_cash": true, "minimum_purchasable_lots": 5})
        );
        let both = json!({"target_gross_budget_jpy": 1, "minimum_purchasable_lots": 5, "budget_follows_cash": true});
        assert_eq!(of(both).unwrap(), follows);
        let off = json!({"target_gross_budget_jpy": 9, "minimum_purchasable_lots": 5, "budget_follows_cash": false});
        assert_eq!(of(off).unwrap().target_gross_budget_jpy, 9);
        assert!(of(json!({"budget_follows_cash": false, "minimum_purchasable_lots": 5})).is_err());
        assert!(of(json!({"minimum_purchasable_lots": 5})).is_err());
        assert!(of(json!({"budget_follows_cash": 1, "minimum_purchasable_lots": 5})).is_err());
        assert!(
            of(json!({"budget_follows_cash": true, "minimum_purchasable_lots": 5, "x": 1}))
                .is_err()
        );
    }

    #[test]
    fn a_split_of_known_returns() {
        let run = |cash: &str| Run {
            set: 0,
            labels: Map::new(),
            settings: Settings {
                target_gross_budget_jpy: 1_000_000,
                minimum_purchasable_lots: 1,
            },
            group: 0,
            allocation: None,
            max_positions: None,
            position_budget: None,
            cash: cash.parse().unwrap(),
        };
        let runs = [run("1"), run("2"), run("3")];
        let d = |s: &str| Date::parse(s).unwrap();
        // Two windows before 03-01, one across it, two after it.
        let windows = [
            (d("2024-01-04"), d("2024-01-31")),
            (d("2024-02-01"), d("2024-02-28")),
            (d("2024-02-15"), d("2024-03-15")),
            (d("2024-03-01"), d("2024-03-29")),
            (d("2024-04-01"), d("2024-04-30")),
        ];
        // Learning medians 0.15, 0.25, 0.35; evaluation medians 0.3, 0.1, 0.2.
        let returns = vec![
            vec![0.1, 0.2, 9.0, 0.2, 0.4],
            vec![0.2, 0.3, 9.0, 0.0, 0.2],
            vec![0.3, 0.4, 9.0, 0.1, 0.3],
        ];
        let out = split_parts(d("2024-03-01"), &runs, &windows, &returns);
        assert_eq!(
            (&out["learn_windows"], &out["test_windows"], &out["across"]),
            (&json!(2), &json!(2), &json!(1))
        );
        assert_eq!(out["runs"][2]["learn"]["median"], 0.35);
        assert!((out["runs"][0]["test"]["median"].as_f64().unwrap() - 0.3).abs() < 1e-12);
        // Ranks (1, 2, 3) against (3, 1, 2): Spearman -0.5.
        assert!((out["rank_corr_medians"].as_f64().unwrap() + 0.5).abs() < 1e-12);
        // The best learner (the third) is second of three in the evaluation part.
        assert_eq!(out["best_in_learn"]["run"], 2);
        assert_eq!(out["best_in_learn"]["test_place"], 2);
        // With two runs there is no correlation.
        let out = split_parts(d("2024-03-01"), &runs[..2], &windows, &returns[..2]);
        assert!(out["rank_corr_medians"].is_null());
    }

    /// With no window in the evaluation part (or none the best run ran) nothing is known of how
    /// the best learner does there: it has no place, not the first.
    #[test]
    fn the_best_learner_has_no_place_without_an_evaluation() {
        let run = |cash: &str| Run {
            set: 0,
            labels: Map::new(),
            settings: Settings {
                target_gross_budget_jpy: 1_000_000,
                minimum_purchasable_lots: 1,
            },
            group: 0,
            allocation: None,
            max_positions: None,
            position_budget: None,
            cash: cash.parse().unwrap(),
        };
        let runs = [run("1"), run("2")];
        let d = |s: &str| Date::parse(s).unwrap();
        let windows = [
            (d("2024-01-04"), d("2024-01-31")),
            (d("2024-02-01"), d("2024-02-28")),
        ];
        let returns = vec![vec![0.1, 0.2], vec![0.3, 0.4]];
        // Every window ends before the split: the evaluation part is empty.
        let out = split_parts(d("2024-03-01"), &runs, &windows, &returns);
        assert_eq!(out["test_windows"], 0);
        assert_eq!(out["best_in_learn"]["run"], 1);
        assert!(out["best_in_learn"]["test_median"].is_null());
        assert!(
            out["best_in_learn"]["test_place"].is_null(),
            "{}",
            out["best_in_learn"]
        );
        // The best learner ran no window of the evaluation part while another run did: the
        // other run's median does not put it first either.
        let windows = [
            (d("2024-01-04"), d("2024-01-31")),
            (d("2024-03-01"), d("2024-03-29")),
        ];
        let returns = vec![vec![0.1, 0.2], vec![0.3, f64::NAN]];
        let out = split_parts(d("2024-03-01"), &runs, &windows, &returns);
        assert_eq!(out["best_in_learn"]["run"], 1);
        assert!(out["best_in_learn"]["test_place"].is_null());
    }

    #[test]
    fn a_run_refused_in_one_window_has_no_curve() {
        let run = |cash: &str| Run {
            set: 0,
            labels: Map::new(),
            settings: Settings {
                target_gross_budget_jpy: 1_000_000,
                minimum_purchasable_lots: 1,
            },
            group: 0,
            allocation: None,
            max_positions: None,
            position_budget: None,
            cash: cash.parse().unwrap(),
        };
        let runs = [run("100"), run("100")];
        let ran = || {
            let values = OnceLock::new();
            values
                .set(WindowValues {
                    equity: vec![100.0, 110.0],
                    ..WindowValues::default()
                })
                .unwrap();
            values
        };
        // The second run's first window ran and its second was refused.
        let values = vec![vec![ran(), ran()], vec![ran(), OnceLock::new()]];
        let refused = [None, Some(QqlError::new("X", "refused"))];
        let series = equity_series(&runs, &values, &refused);
        assert_eq!(series["equity"][0]["curves"].as_array().unwrap().len(), 2);
        assert_eq!(series["equity"][1]["curves"], json!([]));
        assert_eq!(series["equity"][1]["sessions"], 0);
    }

    #[test]
    fn spearman_of_ranks() {
        assert_eq!(ranks(&[3.0, 1.0, 3.0, 2.0]), [3.5, 1.0, 3.5, 2.0]);
        assert!((spearman(&[1.0, 2.0, 3.0, 4.0], &[10.0, 20.0, 30.0, 40.0]) - 1.0).abs() < 1e-12);
        assert!((spearman(&[1.0, 2.0, 3.0], &[3.0, 2.0, 1.0]) + 1.0).abs() < 1e-12);
        assert!(spearman(&[1.0, 2.0], &[1.0, 2.0]).is_nan());
    }
}
