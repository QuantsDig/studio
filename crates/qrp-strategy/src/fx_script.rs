//! The script of a Strategy that trades the bars of a currency pair (docs/spec/strategy.md
//! §2.2a). It names its market in its first statement, `market(fx, asset = …, frame = …)`;
//! the rest are parameters (`$name: number`, written `$name` where the number goes),
//! variables (`name = expression`, text put into the expressions that use them) and, per side (`side = short`; a statement without it is the long side's), one
//! `entry(…)` and its ways out: `exit(…)`, `stop_loss(…)`, `take_profit(…)`, `max_bars(…)`.
//!
//! [`parse`] reads the statements; what they mean is the `fx_trial` of docs/spec/qql.md
//! §2.11 ([`FxScript::trial_keys`] gives its `asset`, `frame`, `let`, `long` and `short`),
//! which also checks the expressions. A script saved so is kept in the store as any other:
//! the saved record has no field for the market, the script says it.

use qrp_dsl::Span;
use serde_json::{Map, Value, json};

use crate::script::{
    ATTRIBUTE_COMMENT, ScriptDiagnostic, attribute, is_assignment, is_ident_char, is_ident_start,
    refuse, skip_blanks, split_arguments, statements, strip_comments, trimmed, word,
};

/// The code of a run of the stock market's asked of a script of this market.
pub const MARKET_FX: &str = "STRATEGY_MARKET_FX";

const INVALID: &str = "STRATEGY_FX_SCRIPT";

/// The statements an FX script is written with: `market(…)` first, then the rules of a side.
pub const STATEMENTS: [&str; 20] = [
    "market",
    "hours",
    "intrabar",
    "entry",
    "exit",
    "stop_loss",
    "take_profit",
    "max_bars",
    "stop_loss_close",
    "take_profit_close",
    "stop_trail",
    "stop_breakeven",
    "stop_step",
    "entry_limit",
    "entry_stop",
    "add",
    "scale_out",
    "stop_loss_all",
    "take_profit_all",
    "max_bars_all",
];

/// The most `scale_out(…)` statements of a side (the stages of a partial close).
pub const MAX_SCALE_OUTS: usize = 4;

/// The statements a trial follows and the watching of a bound Strategy does not yet (the
/// stop moved while a position is held, and the levels looked at by a bar's close:
/// docs/spec/live.md §5, the places B and C).
pub const TRIAL_ONLY: [&str; 12] = [
    "stop_loss_close",
    "take_profit_close",
    "stop_trail",
    "stop_breakeven",
    "stop_step",
    "entry_limit",
    "entry_stop",
    "add",
    "scale_out",
    "stop_loss_all",
    "take_profit_all",
    "max_bars_all",
];

/// Of [`TRIAL_ONLY`], the statements from this one on are those of the lots (`add`,
/// `scale_out`, `stop_loss_all`, `take_profit_all`, `max_bars_all`): the watching of a bound
/// Strategy follows them (its calls tell the lots, docs/spec/qql.md 2.11d); the orders sent
/// for a mark do not yet.
pub const LOTS_FROM: usize = 7;

/// What a script with a `carry` line names among the statements only a trial follows
/// ([`FxScript::trial_only`]).
pub const CARRY: &str = "carry";

/// What a script with an `intrabar()` statement names among the statements only a trial
/// follows ([`FxScript::trial_only`]).
pub const INTRABAR: &str = "intrabar";

/// `式 from 初めの式`: the text before and after the last `from` outside every parenthesis
/// and string, or `None` where there is none (or a side is empty).
pub fn split_from(text: &str) -> Option<(&str, &str)> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let (mut depth, mut in_string, mut found) = (0usize, false, None);
    for (at, c) in text.char_indices() {
        match c {
            '"' => in_string = !in_string,
            '(' if !in_string => depth += 1,
            ')' if !in_string => depth = depth.saturating_sub(1),
            'f' if !in_string
                && depth == 0
                && text[at..].starts_with("from")
                && !text[..at].chars().next_back().is_some_and(word)
                && !text[at + 4..].chars().next().is_some_and(word) =>
            {
                found = Some(at);
            }
            _ => {}
        }
    }
    let at = found?;
    let (row, first) = (text[..at].trim(), text[at + 4..].trim());
    (!row.is_empty() && !first.is_empty()).then_some((row, first))
}

/// A stop-loss or a take-profit: a ratio of the entry price, or an expression of one.
#[derive(Clone, PartialEq, Debug)]
pub enum FxLevel {
    Ratio(f64),
    Expression(String),
}

impl FxLevel {
    fn json(&self) -> Value {
        match self {
            FxLevel::Ratio(v) => json!(v),
            FxLevel::Expression(text) => json!(text),
        }
    }
}

/// One side's rules, as written.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct FxSide {
    /// The arguments of `entry(…)`, all required.
    pub entry: Vec<String>,
    /// The arguments of `exit(…)`, any of which leaves.
    pub exit: Vec<String>,
    pub stop_loss: Option<FxLevel>,
    pub take_profit: Option<FxLevel>,
    /// `stop_loss_close(…)`, `take_profit_close(…)`: the same distances looked at by the
    /// close of a bar (the `fx_trial` keys of the same names, docs/spec/qql.md §2.11).
    pub stop_loss_close: Option<FxLevel>,
    pub take_profit_close: Option<FxLevel>,
    /// `stop_trail(…)`, `stop_breakeven(…)`, `stop_step(…)`: the stop moved while the
    /// position is held (the same keys of an `fx_trial`). The step is the number as written.
    pub stop_trail: Option<FxLevel>,
    pub stop_breakeven: Option<FxLevel>,
    pub stop_step: Option<String>,
    pub max_bars: Option<u64>,
    /// `max_bars($name)` of a parameter read by its name ([`parse_naming`]): the name
    /// written in its place.
    pub max_bars_name: Option<String>,
    /// `add(cond, qty = 1, max_lots = 4)`: a lot of `qty` (multiples of the first entry) is
    /// added when `cond` holds while held, up to `max_lots` lots held.
    pub add: Option<FxAdd>,
    /// `scale_out(cond, qty = 0.5)`: up to [`MAX_SCALE_OUTS`], each fires once in a trade.
    pub scale_out: Vec<FxScaleOut>,
    /// `stop_loss_all(…)`, `take_profit_all(…)`: the distances of the whole position, from
    /// the average entry price; `max_bars_all(…)`: the trade's most bars.
    pub stop_loss_all: Option<FxLevel>,
    pub take_profit_all: Option<FxLevel>,
    pub max_bars_all: Option<u64>,
    /// `entry_limit(offset, from = mid, bars = 2, beyond = 0.00001)`: the entry is a limit
    /// order waited for, as the `entry_limit` of an `fx_trial` (docs/spec/qql.md §2.11).
    pub entry_limit: Option<Value>,
    /// `entry_stop(level, bars = 3)`: the entry is a stop order, as the `entry_stop` of an
    /// `fx_trial`.
    pub entry_stop: Option<Value>,
}

/// An `add(…)` statement: the arguments of the condition (all required) and what is added.
#[derive(Clone, PartialEq, Debug)]
pub struct FxAdd {
    pub when: Vec<String>,
    pub qty: f64,
    pub max_lots: u64,
}

/// A `scale_out(…)` statement.
#[derive(Clone, PartialEq, Debug)]
pub struct FxScaleOut {
    pub when: Vec<String>,
    pub qty: f64,
}

impl FxSide {
    fn json(&self) -> Value {
        let joined = |parts: &[String], with: &str| match parts {
            [] => Value::Null,
            [one] => json!(one),
            many => json!(
                many.iter()
                    .map(|p| format!("({p})"))
                    .collect::<Vec<_>>()
                    .join(with)
            ),
        };
        let mut written = json!({
            "entry": joined(&self.entry, " & "),
            "exit": joined(&self.exit, " | "),
            "stop_loss": self.stop_loss.as_ref().map(FxLevel::json),
            "take_profit": self.take_profit.as_ref().map(FxLevel::json),
            "max_bars": match &self.max_bars_name {
                Some(name) => json!(name),
                None => json!(self.max_bars),
            },
        });
        // Only when written: a script without them stands for the trial it stood for before.
        for (key, level) in [
            ("stop_loss_close", &self.stop_loss_close),
            ("take_profit_close", &self.take_profit_close),
            ("stop_trail", &self.stop_trail),
            ("stop_breakeven", &self.stop_breakeven),
            ("stop_loss_all", &self.stop_loss_all),
            ("take_profit_all", &self.take_profit_all),
        ] {
            if let Some(level) = level {
                written[key] = level.json();
            }
        }
        if let Some(bars) = self.max_bars_all {
            written["max_bars_all"] = json!(bars);
        }
        for (key, order) in [
            ("entry_limit", &self.entry_limit),
            ("entry_stop", &self.entry_stop),
        ] {
            if let Some(order) = order {
                written[key] = order.clone();
            }
        }
        let all = |when: &[String]| match when {
            [one] => json!(one),
            many => json!(
                many.iter()
                    .map(|p| format!("({p})"))
                    .collect::<Vec<_>>()
                    .join(" & ")
            ),
        };
        if let Some(add) = &self.add {
            written["add"] =
                json!({"when": all(&add.when), "qty": add.qty, "max_lots": add.max_lots});
        }
        if !self.scale_out.is_empty() {
            written["scale_out"] = json!(
                self.scale_out
                    .iter()
                    .map(|s| json!({"when": all(&s.when), "qty": s.qty}))
                    .collect::<Vec<_>>()
            );
        }
        if let Some(step) = &self.stop_step {
            written["stop_step"] = match step.parse::<f64>() {
                Ok(v) => json!(v),
                // A parameter read by its name ([`parse_naming`]).
                Err(_) => json!(step),
            };
        }
        written
    }

    /// The statements written on this side that only a trial follows ([`TRIAL_ONLY`]).
    pub fn trial_only(&self) -> Vec<&'static str> {
        [
            self.stop_loss_close.is_some(),
            self.take_profit_close.is_some(),
            self.stop_trail.is_some(),
            self.stop_breakeven.is_some(),
            self.stop_step.is_some(),
            self.entry_limit.is_some(),
            self.entry_stop.is_some(),
            self.add.is_some(),
            !self.scale_out.is_empty(),
            self.stop_loss_all.is_some(),
            self.take_profit_all.is_some(),
            self.max_bars_all.is_some(),
        ]
        .into_iter()
        .zip(TRIAL_ONLY)
        .filter_map(|(written, name)| written.then_some(name))
        .collect()
    }
}

/// `$name: number` of the script: a number with a name. Where the script writes `$name`, the
/// rules read the number as if it were written there.
#[derive(Clone, PartialEq, Debug)]
pub struct FxParameter {
    pub name: String,
    /// The number, as written.
    pub value: String,
    /// The `@comment "…"` just before it: what the number means, for who reads the script.
    pub comment: Option<String>,
    /// The `@range from..to` just before it: the range a search varies it over, as written.
    /// Never part of what the script means.
    pub range: Option<(String, String)>,
}

/// A script of the FX market, read.
#[derive(Clone, PartialEq, Debug)]
pub struct FxScript {
    /// The pair's asset, or `None` for a script that names no pair: its rules are run on the
    /// pair the trial or the binding names (docs/spec/strategy.md §2.2b).
    pub asset: Option<String>,
    pub frame: String,
    /// The parameters, in written order.
    pub parameters: Vec<FxParameter>,
    /// The variables, in written order (every `$name` is the parameter's number already, as
    /// in the rules of the sides).
    pub variables: Vec<(String, String)>,
    /// `carry 名前 = 式 from 初めの式`, in written order: the name, the row's expression and
    /// what it is from (a value carried from bar to bar, docs/spec/dsl.md §3 `carry`). A trial
    /// follows them; the watching of a bound Strategy does not yet ([`FxScript::trial_only`]).
    pub carries: Vec<(String, String, String)>,
    /// The `@comment "…"` written just before a variable: the variable's name and the text.
    /// Never part of what the script means.
    pub comments: Vec<(String, String)>,
    pub long: Option<FxSide>,
    pub short: Option<FxSide>,
    /// `hours(entry = HH:MM-HH:MM, …, flat = HH:MM)`: the times of day (Japan's) the rules
    /// trade in, as the `hours` of an `fx_trial` (`entry_jst`, `flat_jst`).
    pub hours: Option<Value>,
    /// `intrabar()`: the rules are judged at every minute with the bar being made, as the
    /// `intrabar` of an `fx_trial` (docs/spec/qql.md §2.11e). Only a trial follows it.
    pub intrabar: bool,
}

impl FxScript {
    /// The statements of the lots the script writes ([`LOTS_FROM`]), each once.
    pub fn lots_statements(&self) -> Vec<&'static str> {
        self.trial_only()
            .into_iter()
            .filter(|name| TRIAL_ONLY[LOTS_FROM..].contains(name))
            .collect()
    }

    /// The statements the watching of a bound Strategy follows and the orders sent for a mark
    /// do not yet: the lots ([`LOTS_FROM`]) and `intrabar()`.
    pub fn watch_statements(&self) -> Vec<&'static str> {
        let mut statements = self.lots_statements();
        if self.intrabar {
            statements.push(INTRABAR);
        }
        statements
    }

    /// The statements of the script that only a trial follows, each once ([`TRIAL_ONLY`]):
    /// empty for a script the watching of a bound Strategy follows whole.
    pub fn trial_only(&self) -> Vec<&'static str> {
        let written: Vec<&'static str> = [&self.long, &self.short]
            .into_iter()
            .flatten()
            .flat_map(FxSide::trial_only)
            .collect();
        TRIAL_ONLY
            .into_iter()
            .filter(|name| written.contains(name))
            .chain((!self.carries.is_empty()).then_some(CARRY))
            .chain(self.intrabar.then_some(INTRABAR))
            .collect()
    }

    /// The keys of an `fx_trial` query the script stands for: `asset` (null for a script that
    /// names no pair), `frame`, `let`, `long` and `short`.
    pub fn trial_keys(&self) -> Map<String, Value> {
        // A row is a `let` that says so: `carry 式 from 初めの式` (docs/spec/qql.md §2.11).
        let rows = self
            .carries
            .iter()
            .map(|(name, row, first)| (name.clone(), json!(format!("carry {row} from {first}"))));
        let lets: Map<String, Value> = self
            .variables
            .iter()
            .map(|(name, text)| (name.clone(), json!(text)))
            .chain(rows)
            .collect();
        let mut keys = Map::new();
        keys.insert("asset".into(), json!(self.asset));
        keys.insert("frame".into(), json!(self.frame));
        keys.insert("let".into(), Value::Object(lets));
        keys.insert(
            "long".into(),
            self.long.as_ref().map_or(Value::Null, FxSide::json),
        );
        keys.insert(
            "short".into(),
            self.short.as_ref().map_or(Value::Null, FxSide::json),
        );
        // Only when written: a script without it stands for the trial it stood for before.
        if let Some(hours) = &self.hours {
            keys.insert("hours".into(), hours.clone());
        }
        if self.intrabar {
            keys.insert("intrabar".into(), json!(true));
        }
        keys
    }
}

/// Whether the script names the FX market: its first statement is `market(…)`.
pub fn is_fx(script: &str) -> bool {
    let chars: Vec<char> = script.chars().collect();
    let (code, _) = strip_comments(&chars);
    let start = skip_blanks(&code, 0, code.len());
    let (name, end) = word(&code, Span::new(start, code.len()));
    name == "market" && code.get(skip_blanks(&code, end, code.len())) == Some(&'(')
}

fn text(code: &[char], span: Span) -> String {
    code[span.start..span.end].iter().collect()
}

/// `name = value` of an argument: the name, and the value's span.
fn named(code: &[char], span: Span) -> Option<(String, Span)> {
    if span.start >= span.end || !is_ident_start(code[span.start]) {
        return None;
    }
    let (name, end) = word(code, span);
    let at = skip_blanks(code, end, span.end);
    is_assignment(code, at, span.end).then(|| (name, trimmed(code, Span::new(at + 1, span.end))))
}

/// The arguments between the parentheses that follow the call's name, which must end the
/// statement.
fn call_arguments(
    code: &[char],
    span: Span,
    after_name: usize,
) -> Result<Vec<Span>, ScriptDiagnostic> {
    let open = skip_blanks(code, after_name, span.end);
    if code.get(open) != Some(&'(') || code[span.end - 1] != ')' {
        return Err(refuse(INVALID, "`名前(…)` の形で書きます", span));
    }
    Ok(split_arguments(code, Span::new(open + 1, span.end - 1)))
}

/// Reads a script of the FX market. The expressions are not checked here (the trial's
/// compile checks them).
pub fn parse(script: &str) -> Result<FxScript, ScriptDiagnostic> {
    parse_naming(script, &[])
}

/// [`parse`], with the parameters of `named` (the parameter's name, and the name to write)
/// left as names (`by_name`): where the script writes `$name`, the rules read the name written for it,
/// not the number (a search gives the name its values, docs/spec/qql.md §2.11c `auto`).
pub fn parse_naming(
    script: &str,
    by_name: &[(String, String)],
) -> Result<FxScript, ScriptDiagnostic> {
    let chars: Vec<char> = script.chars().collect();
    let (code, _) = strip_comments(&chars);
    let spans = statements(&code)?;
    let mut market: Option<(Option<String>, String)> = None;
    let mut intrabar = false;
    let mut variables: Vec<(String, String)> = Vec::new();
    let mut carries: Vec<(String, String, String)> = Vec::new();
    let mut parameters: Vec<FxParameter> = Vec::new();
    let mut comments: Vec<(String, String)> = Vec::new();
    // The `@comment` of the line before, and where it is.
    let mut pending: Option<(String, Span)> = None;
    // The `@range` of a line before, and where it is.
    let mut ranged: Option<((String, String), Span)> = None;
    let no_target = |at: Span| {
        refuse(
            INVALID,
            "`@comment` の行の次は、変数（名前 = 式）・`carry` の行・`$名前: 数` の行のどれかです",
            at,
        )
    };
    let mut sides: [Option<FxSide>; 2] = [None, None];
    let mut hours: Option<Value> = None;
    for (index, span) in spans.iter().copied().enumerate() {
        if code[span.start] == '@' {
            if market.is_none() {
                return Err(first_is_market(span));
            }
            if word(&code, Span::new(span.start + 1, span.end)).0 == "range" {
                if ranged.is_some() {
                    return Err(refuse(INVALID, "`@range` は1つの行に1つです", span));
                }
                ranged = Some((read_range(&code, span)?, span));
                continue;
            }
            let (name, value) = attribute(&code, span)?;
            if name != ATTRIBUTE_COMMENT {
                return Err(refuse(
                    INVALID,
                    format!(
                        "FXのscriptに書ける属性は `@comment \"…\"` だけです（`@{name}` は chart の変数用です）"
                    ),
                    span,
                ));
            }
            if pending.is_some() {
                return Err(refuse(
                    INVALID,
                    "`@comment` は1つの行に1つです（2つ続いています）",
                    span,
                ));
            }
            pending = Some((value, span));
            continue;
        }
        if code[span.start] == '$' {
            if market.is_none() {
                return Err(first_is_market(span));
            }
            let (name, value) = read_parameter(&code, span)?;
            if parameters.iter().any(|p| p.name == name) {
                return Err(refuse(
                    INVALID,
                    format!("`${name}` が2回書かれています"),
                    span,
                ));
            }
            parameters.push(FxParameter {
                name,
                value,
                comment: pending.take().map(|(text, _)| text),
                range: ranged.take().map(|(range, _)| range),
            });
            continue;
        }
        let (name, end) = word(&code, span);
        let after = skip_blanks(&code, end, span.end);
        if !name.is_empty()
            && is_ident_start(code[span.start])
            && is_assignment(&code, after, span.end)
        {
            if market.is_none() {
                return Err(first_is_market(span));
            }
            if let Some((_, at)) = ranged {
                return Err(range_target(at));
            }
            let body = filled(
                &code,
                trimmed(&code, Span::new(after + 1, span.end)),
                &parameters,
                by_name,
            )?;
            if body.is_empty() {
                return Err(refuse(
                    INVALID,
                    format!("変数 `{name}` の式がありません"),
                    span,
                ));
            }
            if variables.iter().any(|(n, _)| *n == name)
                || carries.iter().any(|(n, _, _)| *n == name)
            {
                return Err(refuse(
                    INVALID,
                    format!("変数 `{name}` が2回書かれています"),
                    span,
                ));
            }
            if let Some((comment, _)) = pending.take() {
                comments.push((name.clone(), comment));
            }
            variables.push((name, body));
            continue;
        }
        // `carry 名前 = 式 from 初めの式`: a value carried from bar to bar.
        if name == CARRY {
            let shape = || {
                refuse(
                    INVALID,
                    "`carry 名前 = 式 from 初めの式` の形で書きます（例: carry n = if(m.close > m.open, prev.n + 1, 0) from 0）",
                    span,
                )
            };
            let start = skip_blanks(&code, end, span.end);
            if start >= span.end || !is_ident_start(code[start]) {
                return Err(shape());
            }
            let (row_name, name_end) = word(&code, Span::new(start, span.end));
            let equals = skip_blanks(&code, name_end, span.end);
            if !is_assignment(&code, equals, span.end) {
                return Err(shape());
            }
            if market.is_none() {
                return Err(first_is_market(span));
            }
            if let Some((_, at)) = ranged {
                return Err(range_target(at));
            }
            let body = filled(
                &code,
                trimmed(&code, Span::new(equals + 1, span.end)),
                &parameters,
                by_name,
            )?;
            let Some((row, first)) = split_from(&body) else {
                return Err(shape());
            };
            if variables.iter().any(|(n, _)| *n == row_name)
                || carries.iter().any(|(n, _, _)| *n == row_name)
            {
                return Err(refuse(
                    INVALID,
                    format!("変数 `{row_name}` が2回書かれています"),
                    span,
                ));
            }
            if let Some((comment, _)) = pending.take() {
                comments.push((row_name.clone(), comment));
            }
            carries.push((row_name, row.to_owned(), first.to_owned()));
            continue;
        }
        if let Some((_, at)) = pending {
            return Err(no_target(at));
        }
        if let Some((_, at)) = ranged {
            return Err(range_target(at));
        }
        match name.as_str() {
            "market" => {
                if index != 0 || market.is_some() {
                    return Err(refuse(
                        INVALID,
                        "market(…) はscriptの先頭に1つだけ書きます",
                        span,
                    ));
                }
                market = Some(read_market(&code, span, end)?);
            }
            "hours" => {
                if market.is_none() {
                    return Err(first_is_market(span));
                }
                if hours.is_some() {
                    return Err(refuse(INVALID, "hours(…) は1つだけ書きます", span));
                }
                hours = Some(read_hours(&code, span, end)?);
            }
            "intrabar" => {
                if market.is_none() {
                    return Err(first_is_market(span));
                }
                if intrabar {
                    return Err(refuse(INVALID, "intrabar() は1つだけ書きます", span));
                }
                if !call_arguments(&code, span, end)?
                    .iter()
                    .all(|a| a.start >= a.end)
                {
                    return Err(refuse(
                        INVALID,
                        "intrabar() は引数なしで書きます（長い足の規則を、足が終わるのを待たず1分ごとに判断します。試算だけ）",
                        span,
                    ));
                }
                intrabar = true;
            }
            statement if STATEMENTS.contains(&statement) => {
                if market.is_none() {
                    return Err(first_is_market(span));
                }
                let mut arguments = call_arguments(&code, span, end)?;
                // `side = short` (or `long`) names the side; without it, the long side.
                let mut side = 0;
                let mut seen = false;
                let mut kept = Vec::new();
                // `qty = …` and `max_lots = …` of `add(…)` and `scale_out(…)`.
                let mut keyed: Vec<(String, String, Span)> = Vec::new();
                for argument in arguments.drain(..) {
                    match named(&code, argument) {
                        Some((key, value)) if key == "side" => {
                            if seen {
                                return Err(refuse(INVALID, "side は1つだけ書きます", argument));
                            }
                            seen = true;
                            side = match text(&code, value).as_str() {
                                "long" => 0,
                                "short" => 1,
                                _ => {
                                    return Err(refuse(
                                        INVALID,
                                        "side は long（買いから）か short（売りから）です",
                                        argument,
                                    ));
                                }
                            };
                        }
                        Some((key, value))
                            if (key == "qty" && matches!(name.as_str(), "add" | "scale_out"))
                                || (key == "max_lots" && name == "add")
                                || (key == "bars"
                                    && matches!(name.as_str(), "entry_limit" | "entry_stop"))
                                || (matches!(key.as_str(), "from" | "beyond")
                                    && name == "entry_limit") =>
                        {
                            if keyed.iter().any(|(k, _, _)| *k == key) {
                                return Err(refuse(
                                    INVALID,
                                    format!("{key} は1つだけ書きます"),
                                    argument,
                                ));
                            }
                            let text = filled(&code, value, &parameters, by_name)?;
                            keyed.push((key, text, argument));
                        }
                        Some((key, _)) => {
                            let allowed = match name.as_str() {
                                "add" => "side = long / short、qty、max_lots",
                                "scale_out" => "side = long / short、qty",
                                "entry_limit" => "side = long / short、from、bars、beyond",
                                "entry_stop" => "side = long / short、bars",
                                _ => "side = long / short",
                            };
                            return Err(refuse(
                                INVALID,
                                format!(
                                    "{name}(…) に `{key} = …` は書けません（書けるのは {allowed}）"
                                ),
                                argument,
                            ));
                        }
                        None => kept.push(argument),
                    }
                }
                if kept.is_empty() || kept.iter().any(|a| a.start >= a.end) {
                    return Err(refuse(
                        INVALID,
                        format!("{name}(…) の中身がありません"),
                        span,
                    ));
                }
                let rules = sides[side].get_or_insert_with(FxSide::default);
                let side_name = ["long", "short"][side];
                let twice = || {
                    refuse(
                        INVALID,
                        format!("{name}(…) は向きごとに1つです（{side_name} に2つあります）"),
                        span,
                    )
                };
                let texts = kept
                    .iter()
                    .map(|a| filled(&code, *a, &parameters, by_name))
                    .collect::<Result<Vec<String>, _>>()?;
                match name.as_str() {
                    "entry" => {
                        if !rules.entry.is_empty() {
                            return Err(twice());
                        }
                        rules.entry = texts;
                    }
                    "exit" => {
                        if !rules.exit.is_empty() {
                            return Err(twice());
                        }
                        rules.exit = texts;
                    }
                    "add" => {
                        if rules.add.is_some() {
                            return Err(twice());
                        }
                        let number = |key: &str, default: f64| {
                            keyed.iter().find(|(k, _, _)| k == key).map_or(
                                Ok(default),
                                |(_, text, at)| {
                                    text.parse::<f64>().map_err(|_| {
                                        refuse(INVALID, format!("{key} は数を書きます"), *at)
                                    })
                                },
                            )
                        };
                        let qty = number("qty", 1.0)?;
                        let most = number("max_lots", 4.0)?;
                        if !(qty.is_finite() && qty > 0.0 && qty <= 8.0) {
                            return Err(refuse(
                                INVALID,
                                "add(…) の qty は0より大きく8以下の数です（最初の建てを1とした倍数）",
                                span,
                            ));
                        }
                        if !(most.fract() == 0.0 && (2.0..=8.0).contains(&most)) {
                            return Err(refuse(
                                INVALID,
                                "add(…) の max_lots は2〜8の整数です（同時に持つロットの上限。最初の建ても数える）",
                                span,
                            ));
                        }
                        rules.add = Some(FxAdd {
                            when: texts,
                            qty,
                            max_lots: most as u64,
                        });
                    }
                    "scale_out" => {
                        if rules.scale_out.len() >= MAX_SCALE_OUTS {
                            return Err(refuse(
                                INVALID,
                                format!(
                                    "scale_out(…) は向きごとに{MAX_SCALE_OUTS}つまでです（{side_name} に{}つあります）",
                                    rules.scale_out.len() + 1
                                ),
                                span,
                            ));
                        }
                        let qty = match keyed.iter().find(|(k, _, _)| k == "qty") {
                            None => 0.5,
                            Some((_, text, at)) => text
                                .parse::<f64>()
                                .map_err(|_| refuse(INVALID, "qty は数を書きます", *at))?,
                        };
                        if !(qty.is_finite() && qty > 0.0 && qty <= 8.0) {
                            return Err(refuse(
                                INVALID,
                                "scale_out(…) の qty は0より大きく8以下の数です（最初の建てを1とした倍数。残りの割合ではありません）",
                                span,
                            ));
                        }
                        rules.scale_out.push(FxScaleOut { when: texts, qty });
                    }
                    "entry_limit" | "entry_stop" => {
                        let limit = name == "entry_limit";
                        if (limit && rules.entry_limit.is_some())
                            || (!limit && rules.entry_stop.is_some())
                        {
                            return Err(twice());
                        }
                        let [value] = texts.as_slice() else {
                            return Err(refuse(
                                INVALID,
                                if limit {
                                    "entry_limit(…) は指値の離し幅（判断した足の終値から有利な側へ離す比。0.0005 は0.05%。数値の式も書けます）を1つ書きます"
                                } else {
                                    "entry_stop(…) は逆指値のレベル（価格か、判断した足の終値でわかっている数値の式）を1つ書きます"
                                },
                                span,
                            ));
                        };
                        // A number as a number; what is not one is an expression (or the name of a
                        // parameter a search varies), which the trial's compile reads.
                        let as_value = |text: &str| match text.parse::<f64>() {
                            Ok(v) if v.is_finite() => json!(v),
                            _ => json!(text),
                        };
                        let mut order = Map::new();
                        order.insert(
                            if limit { "offset" } else { "level" }.into(),
                            as_value(value),
                        );
                        for (key, text, at) in &keyed {
                            let written = match key.as_str() {
                                "from" => {
                                    if !matches!(text.as_str(), "bid" | "ask" | "mid") {
                                        return Err(refuse(
                                            INVALID,
                                            "entry_limit(…) の from は bid・ask・mid のどれかです",
                                            *at,
                                        ));
                                    }
                                    json!(text)
                                }
                                "bars" => match text.parse::<u64>() {
                                    Ok(n) if n >= 1 => json!(n),
                                    _ if by_name.iter().any(|(_, w)| w == text) => json!(text),
                                    _ => {
                                        return Err(refuse(
                                            INVALID,
                                            "bars は1以上の整数です（注文を待つ足の数）",
                                            *at,
                                        ));
                                    }
                                },
                                _ => match text.parse::<f64>() {
                                    Ok(v) if v.is_finite() && (0.0..1.0).contains(&v) => json!(v),
                                    _ if by_name.iter().any(|(_, w)| w == text) => json!(text),
                                    _ => {
                                        return Err(refuse(
                                            INVALID,
                                            "beyond は0以上1未満の数です（指値を越えて約定とみなす比）",
                                            *at,
                                        ));
                                    }
                                },
                            };
                            order.insert(key.clone(), written);
                        }
                        let slot = if limit {
                            &mut rules.entry_limit
                        } else {
                            &mut rules.entry_stop
                        };
                        *slot = Some(Value::Object(order));
                    }
                    "max_bars_all" => {
                        if rules.max_bars_all.is_some() {
                            return Err(twice());
                        }
                        let bars = match texts.as_slice() {
                            [one] => one.parse::<u64>().ok().filter(|n| *n >= 1),
                            _ => None,
                        };
                        rules.max_bars_all = Some(bars.ok_or_else(|| {
                            refuse(
                                INVALID,
                                "max_bars_all(…) は1以上の整数を1つ書きます（取引の最初の建てから数えた足の数の上限）",
                                span,
                            )
                        })?);
                    }
                    "max_bars" => {
                        if rules.max_bars.is_some() || rules.max_bars_name.is_some() {
                            return Err(twice());
                        }
                        if let [one] = texts.as_slice()
                            && by_name.iter().any(|(_, written)| written == one)
                        {
                            rules.max_bars_name = Some(one.clone());
                            continue;
                        }
                        let bars = match texts.as_slice() {
                            [one] => one.parse::<u64>().ok().filter(|n| *n >= 1),
                            _ => None,
                        };
                        rules.max_bars = Some(bars.ok_or_else(|| {
                            refuse(
                                INVALID,
                                "max_bars(…) は1以上の整数を1つ書きます（持つ足の数の上限）",
                                span,
                            )
                        })?);
                    }
                    "stop_step" => {
                        if rules.stop_step.is_some() {
                            return Err(twice());
                        }
                        let step = match texts.as_slice() {
                            [one]
                                if by_name.iter().any(|(_, written)| written == one)
                                    || one
                                        .parse::<f64>()
                                        .is_ok_and(|v| v.is_finite() && v > 0.0 && v < 1.0) =>
                            {
                                Some(one.clone())
                            }
                            _ => None,
                        };
                        rules.stop_step = Some(step.ok_or_else(|| {
                            refuse(
                                INVALID,
                                "stop_step(…) は0より大きく1より小さい数を1つ書きます（建てた値に対する比。損切りを動かす最小の幅）",
                                span,
                            )
                        })?);
                    }
                    level => {
                        let slot = match level {
                            "stop_loss" => &mut rules.stop_loss,
                            "take_profit" => &mut rules.take_profit,
                            "stop_loss_close" => &mut rules.stop_loss_close,
                            "take_profit_close" => &mut rules.take_profit_close,
                            "stop_trail" => &mut rules.stop_trail,
                            "stop_loss_all" => &mut rules.stop_loss_all,
                            "take_profit_all" => &mut rules.take_profit_all,
                            _ => &mut rules.stop_breakeven,
                        };
                        if slot.is_some() {
                            return Err(twice());
                        }
                        let [one] = texts.as_slice() else {
                            return Err(refuse(
                                INVALID,
                                format!(
                                    "{level}(…) は値を1つ書きます（比。0.002 は0.2%。stop_trail はその足の終値に対する比、ほかは建てた値に対する比。数値の式も書けます）"
                                ),
                                span,
                            ));
                        };
                        *slot = Some(match one.parse::<f64>() {
                            Ok(v) => FxLevel::Ratio(v),
                            Err(_) => FxLevel::Expression(one.clone()),
                        });
                    }
                }
            }
            _ => {
                if market.is_none() {
                    return Err(first_is_market(span));
                }
                return Err(refuse(
                    INVALID,
                    "FXのscriptに書けるのは、`$名前: 数`、変数（名前 = 式）、その前の `@comment \"…\"` と entry・exit・stop_loss・take_profit・max_bars・hours と、stop_loss_close・take_profit_close・stop_trail・stop_breakeven・stop_step と、entry_limit・entry_stop（指値・逆指値で入る）と、add・scale_out・stop_loss_all・take_profit_all・max_bars_all と、intrabar() です（import・universe・select・exit_held・exit1・use・chart・snapshot・track はまだ書けません）",
                    span,
                ));
            }
        }
    }
    if let Some((_, at)) = pending {
        return Err(no_target(at));
    }
    if let Some((_, at)) = ranged {
        return Err(range_target(at));
    }
    let Some((asset, frame)) = market else {
        return Err(first_is_market(Span::new(0, 0)));
    };
    let [long, short] = sides;
    for (side, name) in [(&long, "long"), (&short, "short")] {
        let Some(side) = side else { continue };
        let at = Span::new(0, 0);
        if side.entry.is_empty() {
            return Err(refuse(
                INVALID,
                format!("{name} の entry(…) がありません（出方だけが書かれています）"),
                at,
            ));
        }
        if side.exit.is_empty()
            && side.stop_loss.is_none()
            && side.take_profit.is_none()
            && side.take_profit_close.is_none()
            && side.max_bars.is_none()
            && side.max_bars_name.is_none()
        {
            return Err(refuse(
                INVALID,
                format!(
                    "{name} に出る方法がありません。exit・stop_loss・take_profit・take_profit_close・max_bars のどれかを書きます{}",
                    if name == "short" {
                        "（side = short を付けます）"
                    } else {
                        ""
                    }
                ),
                at,
            ));
        }
    }
    if long.is_none() && short.is_none() {
        return Err(refuse(
            INVALID,
            "entry(…) がありません（売りからは entry(条件, side = short)）",
            Span::new(0, 0),
        ));
    }
    Ok(FxScript {
        asset,
        frame,
        parameters,
        variables,
        carries,
        comments,
        long,
        short,
        hours,
        intrabar,
    })
}

/// `hours(entry = HH:MM-HH:MM, …, flat = HH:MM)` as the `hours` of an `fx_trial`. The times
/// are checked by the trial's compile, as the expressions are.
fn read_hours(code: &[char], span: Span, after_name: usize) -> Result<Value, ScriptDiagnostic> {
    let shape = |at: Span| {
        refuse(
            INVALID,
            "hours(…) は `hours(entry = 09:00-15:00, entry = 21:00-02:00, flat = 05:30)` の形で書きます（日本時間。entry は入りを許す時間帯で、いくつでも。flat は持っている建玉を手じまう時刻で、1つ。どちらか片方でもよい）",
            at,
        )
    };
    let (mut entry, mut flat) = (Vec::new(), None);
    for argument in call_arguments(code, span, after_name)? {
        match named(code, argument) {
            Some((key, value)) if key == "entry" => {
                let written = text(code, value);
                let (from, to) = written.split_once('-').ok_or_else(|| shape(argument))?;
                entry.push(json!([from.trim(), to.trim()]));
            }
            Some((key, value)) if key == "flat" && flat.is_none() => {
                flat = Some(text(code, value));
            }
            _ => return Err(shape(argument)),
        }
    }
    let mut hours = Map::new();
    if !entry.is_empty() {
        hours.insert("entry_jst".into(), Value::Array(entry));
    }
    if let Some(flat) = flat {
        hours.insert("flat_jst".into(), json!(flat));
    }
    if hours.is_empty() {
        return Err(shape(span));
    }
    Ok(Value::Object(hours))
}

/// `$name: number`: the name and the number as written.
fn read_parameter(code: &[char], span: Span) -> Result<(String, String), ScriptDiagnostic> {
    let shape = || {
        refuse(
            INVALID,
            "parameter は `$名前: 数` と書きます（例 `$rsi_n: 14`。FXのscriptの値は数だけです）",
            span,
        )
    };
    let (name, end) = word(code, Span::new(span.start + 1, span.end));
    let colon = skip_blanks(code, end, span.end);
    if name.is_empty() || !is_ident_start(code[span.start + 1]) || code.get(colon) != Some(&':') {
        return Err(shape());
    }
    let value = text(code, trimmed(code, Span::new(colon + 1, span.end)));
    let digits = value.strip_prefix('-').unwrap_or(&value);
    let plain = !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && value.parse::<f64>().is_ok_and(f64::is_finite);
    if !plain {
        return Err(shape());
    }
    Ok((name, value))
}

fn range_target(at: Span) -> ScriptDiagnostic {
    refuse(
        INVALID,
        "`@range` の行の次は `$名前: 数` の行です（その数を探すときの範囲です）",
        at,
    )
}

/// `@range from..to`: the two numbers as written, the first less than the second.
fn read_range(code: &[char], span: Span) -> Result<(String, String), ScriptDiagnostic> {
    let shape = || {
        refuse(
            INVALID,
            "`@range` は `@range 小さい数..大きい数` と書きます（例 `@range 5..30`）",
            span,
        )
    };
    crate::script::range_numbers(code, span).ok_or_else(shape)
}

/// The text of `span` with every `$name` replaced by the parameter's number (a negative one
/// in parentheses, unless it is the whole text). A `$name` inside a string is left.
fn filled(
    code: &[char],
    span: Span,
    parameters: &[FxParameter],
    named: &[(String, String)],
) -> Result<String, ScriptDiagnostic> {
    let mut out = String::new();
    let mut in_string = false;
    let mut at = span.start;
    while at < span.end {
        let c = code[at];
        if c == '"' {
            in_string = !in_string;
        }
        if c != '$' || in_string {
            out.push(c);
            at += 1;
            continue;
        }
        let (name, end) = word(code, Span::new(at + 1, span.end));
        let Some(parameter) = parameters.iter().find(|p| p.name == name) else {
            return Err(refuse(
                INVALID,
                format!("`${name}` は書かれていません（使う行より前に `${name}: 数` と書きます）"),
                Span::new(at, end.max(at + 1)),
            ));
        };
        let whole = at == span.start && end == span.end;
        if let Some((_, written)) = named.iter().find(|(of, _)| *of == name) {
            out.push_str(written);
        } else if parameter.value.starts_with('-') && !whole {
            out.push_str(&format!("({})", parameter.value));
        } else {
            out.push_str(&parameter.value);
        }
        at = end;
    }
    Ok(out)
}

fn first_is_market(span: Span) -> ScriptDiagnostic {
    refuse(
        INVALID,
        "FXのscriptは、先頭に market(fx, asset = gmo.fx.usdjpy.m1, frame = m5) を書きます",
        span,
    )
}

/// `market(fx, asset = …, frame = …)`: the asset (it may be left out) and the frame.
fn read_market(
    code: &[char],
    span: Span,
    after_name: usize,
) -> Result<(Option<String>, String), ScriptDiagnostic> {
    let arguments = call_arguments(code, span, after_name)?;
    let (mut asset, mut frame) = (None, None);
    for (n, argument) in arguments.iter().copied().enumerate() {
        if n == 0 {
            if text(code, argument) != "fx" {
                return Err(refuse(
                    INVALID,
                    "market(…) の最初は市場の名前で、いま書けるのは fx です",
                    argument,
                ));
            }
            continue;
        }
        let value_of = |value: Span| {
            let value = text(code, value);
            let plain = value.chars().all(|c| is_ident_char(c) || c == '.');
            (!value.is_empty() && plain).then_some(value)
        };
        let unreadable = |what: &str| {
            refuse(
                INVALID,
                format!(
                    "market(fx, …) の {what} の値を読めません（例: asset = gmo.fx.usdjpy.m1, frame = m5）"
                ),
                argument,
            )
        };
        match named(code, argument) {
            Some((key, value)) if key == "asset" && asset.is_none() => {
                asset = Some(value_of(value).ok_or_else(|| unreadable("asset"))?);
            }
            Some((key, value)) if key == "frame" && frame.is_none() => {
                frame = Some(value_of(value).ok_or_else(|| unreadable("frame"))?);
            }
            _ => {
                return Err(refuse(
                    INVALID,
                    "market(fx, …) に書けるのは asset = … と frame = … を1つずつです（asset は省けます）",
                    argument,
                ));
            }
        }
    }
    match frame {
        Some(frame) => Ok((asset, frame)),
        None => Err(refuse(
            INVALID,
            "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5) のように、frame を書きます（asset を省くと、ペアを決めないStrategyです）",
            span,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "# 朝の順張り
market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)

fast = ema(m.close, 12, start=first)  # 短い方
slow = ema(m.close, 26, start=first)

entry(fast > slow, m.hour == 9)
exit(fast < slow)
stop_loss(0.002)
take_profit(0.004)
max_bars(48)

entry(fast < slow & m.hour == 9, side = short)
stop_loss(0.002, side = short)
take_profit(rolling_std(m.close, 20) / m.close, side = short)
";

    #[test]
    fn a_script_of_the_fx_market_reads_into_the_keys_of_a_trial() {
        assert!(is_fx(SCRIPT));
        assert!(!is_fx(
            "import primary jp.stock.daily as s\nentry(s.close > 0)"
        ));
        assert!(!is_fx("market = 1"));
        let script = parse(SCRIPT).unwrap();
        assert_eq!(
            Value::Object(script.trial_keys()),
            json!({
                "asset": "gmo.fx.usdjpy.m1",
                "frame": "m5",
                "let": {
                    "fast": "ema(m.close, 12, start=first)",
                    "slow": "ema(m.close, 26, start=first)",
                },
                "long": {
                    "entry": "(fast > slow) & (m.hour == 9)",
                    "exit": "fast < slow",
                    "stop_loss": 0.002,
                    "take_profit": 0.004,
                    "max_bars": 48,
                },
                "short": {
                    "entry": "fast < slow & m.hour == 9",
                    "exit": null,
                    "stop_loss": 0.002,
                    "take_profit": "rolling_std(m.close, 20) / m.close",
                    "max_bars": null,
                },
            })
        );
        // One side alone.
        let long = parse(
            "market(fx, asset = gmo.fx.usdjpy.m1, frame = h1)\nentry(m.close > 0)\nmax_bars(3)",
        )
        .unwrap();
        assert!(long.short.is_none());
        assert_eq!(long.trial_keys()["short"], Value::Null);
    }

    /// `entry_limit`, `entry_stop` and `intrabar()` are the keys of the same names of the trial
    /// (docs/spec/qql.md 2.11, 2.11e), written only when the script writes them; only a trial
    /// follows them.
    #[test]
    fn the_entry_orders_and_intrabar_are_the_trials_keys() {
        let head = "market(fx, frame = m15)
$wait: 3
entry(m.close > lag(m.close, 1))
stop_loss(0.002)
";
        let plain = parse(head).unwrap();
        assert!(!plain.intrabar && plain.trial_only().is_empty());
        assert!(!plain.trial_keys().contains_key("intrabar"));
        assert!(plain.trial_keys()["long"].get("entry_stop").is_none());
        let script = parse(&format!(
            "{head}entry_stop(rolling_max(m.high, 9), bars = $wait)
entry_limit(0.0005, from = mid, bars = 2, beyond = 0.00001, side = short)
entry(m.close < lag(m.close, 1), side = short)
stop_loss(0.002, side = short)
intrabar()"
        ))
        .unwrap();
        let keys = script.trial_keys();
        assert_eq!(keys["intrabar"], json!(true));
        assert_eq!(
            keys["long"]["entry_stop"],
            json!({"level": "rolling_max(m.high, 9)", "bars": 3})
        );
        assert_eq!(
            keys["short"]["entry_limit"],
            json!({"offset": 0.0005, "from": "mid", "bars": 2, "beyond": 0.00001})
        );
        assert_eq!(script.trial_only(), ["entry_limit", "entry_stop", INTRABAR]);
        // They are not the statements of the lots.
        assert!(script.lots_statements().is_empty());
        for (written, word) in [
            ("entry_stop(1.2, 1.3)", "1つ"),
            ("entry_stop(1.2, from = mid)", "書けません"),
            ("entry_stop(1.2, bars = 0)", "bars"),
            ("entry_limit(0.1, from = high)", "bid・ask・mid"),
            ("entry_limit(0.1, beyond = 1.5)", "beyond"),
            ("entry_stop(1.2)\nentry_stop(1.3)", "向きごとに1つ"),
            ("intrabar()\nintrabar()", "1つだけ"),
            ("intrabar(1)", "引数なし"),
        ] {
            let refused = parse(&format!("{head}{written}")).unwrap_err();
            assert!(
                refused.message.contains(word),
                "{written}: {}",
                refused.message
            );
        }
    }

    /// Lots added and closed in parts, and the levels of the whole position, are the keys of the
    /// same names of the trial (docs/spec/qql.md 2.11d), written only when the script writes them.
    #[test]
    fn the_lots_statements_are_the_trials_keys() {
        let head = "market(fx, frame = m5)\nentry(m.close > lag(m.close, 1))\nstop_loss(0.002)\n";
        let script = parse(&format!(
            "{head}add(m.close > lag(m.close, 3), qty = 2, max_lots = 6)\nscale_out(m.close > lag(m.close, 5))\nscale_out(m.close > lag(m.close, 9), qty = 0.25)\nstop_loss_all(0.01)\ntake_profit_all(0.02)\nmax_bars_all(40)"
        ))
        .unwrap();
        assert_eq!(
            script.trial_keys()["long"],
            json!({
                "entry": "m.close > lag(m.close, 1)",
                "exit": null,
                "stop_loss": 0.002,
                "take_profit": null,
                "max_bars": null,
                "stop_loss_all": 0.01,
                "take_profit_all": 0.02,
                "max_bars_all": 40,
                "add": {"when": "m.close > lag(m.close, 3)", "qty": 2.0, "max_lots": 6},
                "scale_out": [
                    {"when": "m.close > lag(m.close, 5)", "qty": 0.5},
                    {"when": "m.close > lag(m.close, 9)", "qty": 0.25},
                ],
            })
        );
        assert_eq!(
            script.trial_only(),
            [
                "add",
                "scale_out",
                "stop_loss_all",
                "take_profit_all",
                "max_bars_all"
            ]
        );
        // The defaults, and what is refused.
        let one = parse(&format!(
            "{head}add(m.close > m.open)\nscale_out(m.close < m.open)"
        ))
        .unwrap();
        assert_eq!(
            one.trial_keys()["long"]["add"],
            json!({"when": "m.close > m.open", "qty": 1.0, "max_lots": 4})
        );
        assert_eq!(one.trial_keys()["long"]["scale_out"][0]["qty"], 0.5);
        for (text, why) in [
            (
                "add(m.close > m.open)\nadd(m.close < m.open)",
                "向きごとに1つ",
            ),
            ("add(m.close > m.open, qty = 0)", "qty"),
            ("add(m.close > m.open, max_lots = 9)", "max_lots"),
            ("add(m.close > m.open, max_lots = 1)", "max_lots"),
            ("add(m.close > m.open, qty = 1, qty = 2)", "qty は1つだけ"),
            ("scale_out(m.close > m.open, max_lots = 2)", "書けません"),
            ("scale_out(m.close > m.open, qty = 9)", "qty"),
            ("max_bars_all(0)", "1以上"),
            ("stop_loss_all(0.01, 0.02)", "値を1つ"),
            (
                "scale_out(m.close > 1)\nscale_out(m.close > 2)\nscale_out(m.close > 3)\nscale_out(m.close > 4)\nscale_out(m.close > 5)",
                "4つまで",
            ),
        ] {
            let err = parse(&format!("{head}{text}")).unwrap_err();
            assert!(err.message.contains(why), "{text}: {}", err.message);
        }
    }

    /// The stop moved while a position is held and the levels looked at by a bar's close are
    /// the keys of the same names of the trial, written only when the script writes them.
    #[test]
    fn the_moving_stop_and_the_levels_by_the_close_are_the_trials_keys() {
        let head = "market(fx, frame = m5)\n$w: 0.001\natr = wilder_mean(m.high - m.low, 14, start=first) / m.close\nentry(m.close > lag(m.close, 1))\nstop_loss(2 * atr)\n";
        let script = parse(&format!(
            "{head}stop_trail(3 * atr)\nstop_breakeven($w)\nstop_step(0.0002)\nstop_loss_close(atr)\ntake_profit_close(0.004)\nentry(m.close < lag(m.close, 1), side = short)\ntake_profit_close(0.003, side = short)"
        ))
        .unwrap();
        let keys = script.trial_keys();
        assert_eq!(
            keys["long"],
            json!({
                "entry": "m.close > lag(m.close, 1)",
                "exit": null,
                "stop_loss": "2 * atr",
                "take_profit": null,
                "max_bars": null,
                "stop_loss_close": "atr",
                "take_profit_close": 0.004,
                "stop_trail": "3 * atr",
                "stop_breakeven": 0.001,
                "stop_step": 0.0002,
            })
        );
        // The close of a bar at the take-profit is a way out of its own.
        assert_eq!(
            keys["short"],
            json!({
                "entry": "m.close < lag(m.close, 1)",
                "exit": null,
                "stop_loss": null,
                "take_profit": null,
                "max_bars": null,
                "take_profit_close": 0.003,
            })
        );
        assert_eq!(script.trial_only(), TRIAL_ONLY[..5]);
        assert_eq!(
            parse(&format!("{head}stop_trail(0.001)"))
                .unwrap()
                .trial_only(),
            ["stop_trail"]
        );
        // The statements of the lots are told apart: the watching follows them.
        let lots = parse(&format!(
            "{head}add(m.close > lag(m.close, 2), qty = 1)\nscale_out(m.close < lag(m.close, 1))\nstop_trail(0.001)"
        ))
        .unwrap();
        assert_eq!(lots.trial_only(), ["stop_trail", "add", "scale_out"]);
        assert_eq!(lots.lots_statements(), ["add", "scale_out"]);
        assert!(script.lots_statements().is_empty());
        // A value carried from bar to bar is a `let` that says so, and a trial's only too.
        let carrying = parse(&format!(
            "{head}@comment \"続いた本数\"\ncarry n = if(m.close > m.open, prev.n + $w, 0) from 0\ncarry top = max(prev.top, m.high) from m.high\nexit(n > 3 | m.close < top - atr)"
        ))
        .unwrap();
        assert_eq!(
            carrying.carries,
            [
                (
                    "n".to_owned(),
                    "if(m.close > m.open, prev.n + 0.001, 0)".to_owned(),
                    "0".to_owned()
                ),
                (
                    "top".to_owned(),
                    "max(prev.top, m.high)".to_owned(),
                    "m.high".to_owned()
                ),
            ]
        );
        let lets = &carrying.trial_keys()["let"];
        assert_eq!(
            lets["n"],
            "carry if(m.close > m.open, prev.n + 0.001, 0) from 0"
        );
        assert_eq!(lets["top"], "carry max(prev.top, m.high) from m.high");
        assert_eq!(
            carrying.comments,
            [("n".to_owned(), "続いた本数".to_owned())]
        );
        assert_eq!(carrying.trial_only(), [CARRY]);
        // A variable may still be named `carry`.
        let named = parse(&format!("{head}carry = m.close - m.open\nexit(carry > 0)")).unwrap();
        assert!(named.carries.is_empty() && named.trial_only().is_empty());
        for wrong in [
            "carry n = prev.n + 1",
            "carry n",
            "carry = ",
            "carry n = from 0",
            "carry atr = prev.atr from 0",
        ] {
            assert_eq!(
                parse(&format!("{head}{wrong}")).unwrap_err().code,
                INVALID,
                "{wrong}"
            );
        }
        // A script that writes none of them is followed whole, and says none of the keys.
        let plain = parse(SCRIPT).unwrap();
        assert!(plain.trial_only().is_empty());
        for key in TRIAL_ONLY {
            assert!(plain.trial_keys()["long"].get(key).is_none(), "{key}");
        }
        // One of each for a side, and a step that is a share of the entry price.
        for (more, said) in [
            ("stop_trail(0.001)\nstop_trail(0.002)", "向きごとに1つ"),
            ("stop_step(0)", "0より大きく1より小さい数"),
            ("stop_step(1)", "0より大きく1より小さい数"),
            ("stop_step(atr)", "0より大きく1より小さい数"),
            ("stop_trail(0.001, 0.002)", "値を1つ"),
        ] {
            let refused = parse(&format!("{head}{more}")).unwrap_err();
            assert_eq!(refused.code, INVALID, "{more}");
            assert!(
                refused.message.contains(said),
                "{more}: {}",
                refused.message
            );
        }
        // A parameter read by its name stays a name in the step too.
        let named = parse_naming(
            &format!("{head}stop_trail(0.001)\nstop_step($w)"),
            &[("w".into(), "w".into())],
        )
        .unwrap();
        assert_eq!(named.trial_keys()["long"]["stop_step"], "w");
    }

    /// `hours(…)` is the `hours` of the trial; a script without it has no such key.
    #[test]
    fn the_hours_of_a_script_are_the_hours_of_its_trial() {
        let rules = "entry(m.close > 0)\nmax_bars(3)";
        let script = |hours: &str| format!("market(fx, frame = m5)\n{hours}\n{rules}");
        let plain = parse(&script("")).unwrap();
        assert!(plain.hours.is_none() && !plain.trial_keys().contains_key("hours"));
        let both = parse(&script(
            "hours(entry = 09:00-15:00, entry = 21:00 - 02:00, flat = 05:30)  # 日本時間",
        ))
        .unwrap();
        assert_eq!(
            both.trial_keys()["hours"],
            json!({"entry_jst": [["09:00", "15:00"], ["21:00", "02:00"]], "flat_jst": "05:30"})
        );
        let flat = parse(&script("hours(flat = 05:30)")).unwrap();
        assert_eq!(flat.trial_keys()["hours"], json!({"flat_jst": "05:30"}));
        for wrong in [
            "hours()",
            "hours(09:00-15:00)",
            "hours(entry = 09:00)",
            "hours(flat = 05:30, flat = 06:00)",
            "hours(flat = 05:30, side = short)",
            "hours(flat = 05:30)\nhours(flat = 06:00)",
        ] {
            let refused = parse(&script(wrong)).expect_err(wrong);
            assert!(
                refused.message.contains("hours"),
                "{wrong}: {}",
                refused.message
            );
        }
    }

    #[test]
    fn a_script_that_names_no_pair_is_read_and_its_asset_is_null() {
        let script = parse("market(fx, frame = h1)\nentry(m.close > 0)\nmax_bars(3)").unwrap();
        assert_eq!(script.asset, None);
        assert_eq!(script.frame, "h1");
        let keys = script.trial_keys();
        assert_eq!(keys["asset"], Value::Null);
        assert_eq!(keys["frame"], "h1");
        // The rest is what the same script with a pair says.
        let with = parse(
            "market(fx, asset = gmo.fx.usdjpy.m1, frame = h1)\nentry(m.close > 0)\nmax_bars(3)",
        )
        .unwrap();
        assert_eq!(with.asset.as_deref(), Some("gmo.fx.usdjpy.m1"));
        assert_eq!(keys["long"], with.trial_keys()["long"]);
    }

    #[test]
    fn what_a_script_of_the_fx_market_cannot_say_is_refused_with_the_reason() {
        let market = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\n";
        let refused = |script: &str| parse(script).unwrap_err();
        for (script, part) in [
            (
                "entry(m.close > 0)\nmax_bars(3)".to_owned(),
                "先頭に market",
            ),
            (
                format!("{market}{market}entry(m.close > 0)\nmax_bars(3)"),
                "先頭に1つだけ",
            ),
            (
                "market(jp, asset = a, frame = m5)".to_owned(),
                "いま書けるのは fx",
            ),
            (
                "market(fx, asset = gmo.fx.usdjpy.m1)".to_owned(),
                "frame を書きます",
            ),
            (
                "market(fx, asset = , frame = m5)".to_owned(),
                "asset の値を読めません",
            ),
            (format!("{market}max_bars(3)"), "entry(…) がありません"),
            (
                format!("{market}entry(m.close > 0)"),
                "出る方法がありません",
            ),
            (
                format!(
                    "{market}entry(m.close > 0)\nmax_bars(3)\nentry(m.close < 0, side = short)"
                ),
                "side = short を付けます",
            ),
            (
                format!("{market}entry(m.close > 0)\nentry(m.close > 1)\nmax_bars(3)"),
                "向きごとに1つ",
            ),
            (
                format!("{market}entry(m.close > 0, side = both)\nmax_bars(3)"),
                "long（買いから）か short",
            ),
            (
                format!("{market}entry(m.close > 0, score = 1)\nmax_bars(3)"),
                "書けません",
            ),
            (
                format!("{market}entry(m.close > 0)\nmax_bars(0)"),
                "1以上の整数",
            ),
            (
                format!("{market}entry(m.close > 0)\nstop_loss(0.1, 0.2)"),
                "値を1つ",
            ),
            (
                format!("{market}$w = 3\nentry(m.close > 0)\nmax_bars(3)"),
                "`$名前: 数`",
            ),
            (
                format!("{market}$w: true\nentry(m.close > 0)\nmax_bars(3)"),
                "`$名前: 数`",
            ),
            (
                format!("{market}$w: 3\n$w: 4\nentry(m.close > 0)\nmax_bars($w)"),
                "2回",
            ),
            (
                format!("{market}entry(m.close > $level)\nmax_bars(3)"),
                "書かれていません",
            ),
            (
                format!("{market}@comment \"x\"\nentry(m.close > 0)\nmax_bars(3)"),
                "`@comment` の行の次",
            ),
            (
                format!("{market}entry(m.close > 0)\nmax_bars(3)\n@comment \"x\""),
                "`@comment` の行の次",
            ),
            (
                format!("{market}@label \"x\"\na = 1\nentry(m.close > a)\nmax_bars(3)"),
                "`@comment \"…\"` だけ",
            ),
            (
                format!("{market}universe(m.close > 0)\nentry(m.close > 0)\nmax_bars(3)"),
                "まだ書けません",
            ),
            (
                format!("{market}a = 1\na = 2\nentry(m.close > a)\nmax_bars(3)"),
                "2回",
            ),
        ] {
            let found = refused(&script);
            assert_eq!(found.code, INVALID, "{script}");
            assert!(found.message.contains(part), "{script}: {}", found.message);
        }
        // An attribute's own refusals are the stock market's.
        let found = refused(&format!(
            "{market}@comment x\na = 1\nentry(m.close > a)\nmax_bars(3)"
        ));
        assert_eq!(found.code, "STRATEGY_SCRIPT_ATTRIBUTE_VALUE");
        // The stock market's reading of it says which market it is.
        let found = crate::script::lower(SCRIPT).unwrap_err();
        assert_eq!(found.code, MARKET_FX);
    }

    /// A parameter a search reads by name stays a name in the rules, and the `@range` written
    /// before a parameter is kept beside it (no part of what the script means).
    #[test]
    fn a_parameter_read_by_name_stays_a_name_and_a_range_is_kept_beside_it() {
        let script = "market(fx, frame = h1)\n@comment \"RSI の足の数\"\n@range 5..30\n$n: 14\n@range 0.001..0.01\n$stop: 0.004\n$hold: 24\nr = rolling_mean(m.close, $n)\nentry(m.close > r)\nstop_loss($stop)\nmax_bars($hold)";
        let plain = parse(script).unwrap();
        assert_eq!(
            plain.parameters[0].range,
            Some(("5".to_owned(), "30".to_owned()))
        );
        assert_eq!(
            plain.parameters[1].range,
            Some(("0.001".to_owned(), "0.01".to_owned()))
        );
        assert_eq!(plain.parameters[2].range, None);
        // The range is no part of what the script means.
        assert_eq!(
            plain.trial_keys(),
            parse(
                &script
                    .replace("@range 5..30\n", "")
                    .replace("@range 0.001..0.01\n", "")
            )
            .unwrap()
            .trial_keys()
        );
        let named = parse_naming(
            script,
            &[
                ("n".to_owned(), "n_".to_owned()),
                ("hold".to_owned(), "hold".to_owned()),
            ],
        )
        .unwrap();
        let keys = named.trial_keys();
        assert_eq!(keys["let"]["r"], "rolling_mean(m.close, n_)");
        assert_eq!(keys["long"]["max_bars"], "hold");
        assert_eq!(keys["long"]["stop_loss"], 0.004);
        for (wrong, part) in [
            ("@range 5..30\nr = 1\n", "`$名前: 数` の行"),
            ("@range 30..5\n$n: 14\n", "小さい数..大きい数"),
            ("@range 5\n$n: 14\n", "小さい数..大きい数"),
        ] {
            let found = parse(&format!(
                "market(fx, frame = h1)\n{wrong}entry(m.close > 0)\nmax_bars(3)"
            ))
            .unwrap_err();
            assert!(found.message.contains(part), "{wrong}: {}", found.message);
        }
    }

    /// A script with `$name: number` and `@comment` means what the same script with the
    /// numbers written in means; the names and the comments are kept beside it.
    #[test]
    fn parameters_are_numbers_with_names_and_comments_say_what_they_are() {
        let market = "market(fx, asset = gmo.fx.usdjpy.m1, frame = h1)\n";
        let named = parse(&format!(
            "{market}@comment \"RSI を数える足の数\"\n$rsi_n: 14\n$level: 30  # 売られすぎ\n\
             $drop: -0.5\n@comment \"損切りの幅（建値に対する比）\"\n$stop: 0.004\n$hold: 48\n\
             @comment \"終値の RSI\"\nr = rsi(m.close, $rsi_n)\nlabel = \"$level\"\n\
             entry(r < $level, m.close - $drop > 0)\nstop_loss($stop)\ntake_profit($stop * 2)\n\
             max_bars($hold)\nentry(r > 100 - $level, side = short)\nexit(r < $level, side = short)"
        ))
        .unwrap();
        let plain = parse(&format!(
            "{market}r = rsi(m.close, 14)\nlabel = \"$level\"\n\
             entry(r < 30, m.close - (-0.5) > 0)\nstop_loss(0.004)\ntake_profit(0.004 * 2)\n\
             max_bars(48)\nentry(r > 100 - 30, side = short)\nexit(r < 30, side = short)"
        ))
        .unwrap();
        assert_eq!(named.trial_keys(), plain.trial_keys());
        assert_eq!(
            named.long.as_ref().unwrap().stop_loss,
            Some(FxLevel::Ratio(0.004))
        );
        assert_eq!(named.long.as_ref().unwrap().max_bars, Some(48));
        let said: Vec<(&str, &str, Option<&str>)> = named
            .parameters
            .iter()
            .map(|p| (p.name.as_str(), p.value.as_str(), p.comment.as_deref()))
            .collect();
        assert_eq!(
            said,
            [
                ("rsi_n", "14", Some("RSI を数える足の数")),
                ("level", "30", None),
                ("drop", "-0.5", None),
                ("stop", "0.004", Some("損切りの幅（建値に対する比）")),
                ("hold", "48", None),
            ]
        );
        assert_eq!(named.comments, [("r".to_owned(), "終値の RSI".to_owned())]);
        assert!(plain.parameters.is_empty() && plain.comments.is_empty());
    }
}
