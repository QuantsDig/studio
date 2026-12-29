//! The Strategy script (docs/spec/strategy.md §2.2): the text a Strategy is written and saved
//! in. Lines are `$parameter` declarations, `import`, `snapshot` and `track` lines, variables
//! (`name = expression`) and the calls `entry(...)`, `exit(...)`, `exit1(...)` and
//! `select(...)`; `#` starts a comment.
//!
//! [`lower`] turns a script into the roles of a [`Definition`](crate::Definition): the
//! variables are expanded into the expressions that use them (as text, before parsing, so the
//! evaluator sees what a hand-written expression would be), the arguments of `entry` are
//! joined with `&` into the Filter, those of `exit` and `exit1` with `|`, and comments leave
//! no trace in the definition (a comment never changes what a script means or its digest).
//! Every diagnostic of the lowered definition is put back to the script with
//! [`Lowered::locate`].

use std::collections::{BTreeMap, BTreeSet};

use qrp_dsl::{Function, RESERVED_ALIASES, SNAPSHOT, Span, TRACK, WHEN};

use crate::definition::{Definition, OMITTED_SIGNAL_THRESHOLD, Role, Threshold};

/// A refusal of the script itself (the lowered definition has its own diagnostics).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ScriptDiagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
}

pub(crate) fn refuse(
    code: &'static str,
    message: impl Into<String>,
    span: Span,
) -> ScriptDiagnostic {
    ScriptDiagnostic {
        code,
        message: message.into(),
        span,
    }
}

/// The calls of a script, in the order of their arguments' roles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Call {
    Entry,
    Exit,
    /// `exit_held(…)`: the Exit read only while held (it may read `position`).
    ExitHeld,
    /// `exit1(…)`: the first stage of a staged Exit (strategy.md §4.5).
    Exit1,
    /// `exit2(…)`, `exit3(…)`, `exit4(…)`: the later stages (written after the stage before).
    Exit2,
    Exit3,
    Exit4,
    Select,
    /// `universe(…)`: the population the Strategy's expressions count (docs/spec/dsl.md §5).
    /// Its arguments are all of them required (`&`), as `entry`'s.
    Universe,
    /// `chart(…)`: what the screen draws beside the price (any number of them; they are
    /// not part of the definition).
    Chart,
}

impl Call {
    pub fn name(self) -> &'static str {
        match self {
            Call::Entry => "entry",
            Call::Exit => "exit",
            Call::ExitHeld => "exit_held",
            Call::Exit1 => "exit1",
            Call::Exit2 => "exit2",
            Call::Exit3 => "exit3",
            Call::Exit4 => "exit4",
            Call::Select => "select",
            Call::Universe => "universe",
            Call::Chart => "chart",
        }
    }

    /// The stage (1 to 4) of an `exit1` to `exit4`, which sell part of the holding.
    pub fn stage(self) -> Option<usize> {
        match self {
            Call::Exit1 => Some(1),
            Call::Exit2 => Some(2),
            Call::Exit3 => Some(3),
            Call::Exit4 => Some(4),
            _ => None,
        }
    }

    /// The names an argument `name = value` of the call may have.
    pub fn named_arguments(self) -> &'static [&'static str] {
        self.named()
    }

    fn named(self) -> &'static [&'static str] {
        match self {
            Call::Entry => &["score", "threshold"],
            Call::Exit => &["signal", "threshold"],
            Call::ExitHeld => &[],
            Call::Exit1 | Call::Exit2 | Call::Exit3 | Call::Exit4 => &["ratio"],
            Call::Select | Call::Universe => &[],
            Call::Chart => &[
                "bars", "pane", "axis", "hline", "ymin", "ymax", "mark", "band",
            ],
        }
    }
}

/// What the editor's Help says of one call and of the named arguments it takes.
#[derive(Clone, Copy, Debug)]
pub struct CallHelp {
    pub name: &'static str,
    pub detail: &'static str,
    pub args: &'static [(&'static str, &'static str)],
}

/// The calls of a script and their named arguments, written once for the editor's
/// completion (`GET /api/features/help`).
pub const CALL_HELP: [CallHelp; 10] = [
    CallHelp {
        name: "entry",
        detail: "買う条件。条件は全部ANDで、1つでも偽・未知なら買わない",
        args: &[
            ("score", "買う順位の式(0〜1)。省略すると全候補が同点"),
            (
                "threshold",
                "scoreがこの値以上のものを買う(0〜1、または $parameter)",
            ),
        ],
    },
    CallHelp {
        name: "exit",
        detail: "売る条件(市場の式。position は読めない)。条件のどれかが真なら、保有中なら売り、保有していなければ買わない",
        args: &[
            ("signal", "売る強さの式(0〜1)"),
            ("threshold", "signalがこの値以上なら売る(0〜1)"),
        ],
    },
    CallHelp {
        name: "exit_held",
        detail: "保有中だけ評価する売る条件(保有の値 position.* を読める)。条件のどれかが真なら売る。買う判断は止めない",
        args: &[],
    },
    CallHelp {
        name: "exit1",
        detail: "1段目の売却(任意)。条件のどれかが真なら一部を売る",
        args: &[(
            "ratio",
            "売る割合(0〜1、既定は半分。最初の買いの単元数に対する割合)",
        )],
    },
    CallHelp {
        name: "exit2",
        detail: "2段目の売却(任意、exit1 の後に書く)。1段目を売った後で、条件のどれかが真なら一部を売る(3段目の exit3、4段目の exit4 も同じ)",
        args: &[(
            "ratio",
            "売る割合(0〜1、既定は半分。最初の買いの単元数に対する割合)",
        )],
    },
    CallHelp {
        name: "exit3",
        detail: "3段目の売却(任意、exit2 の後に書く)。2段目を売った後で、条件のどれかが真なら一部を売る",
        args: &[(
            "ratio",
            "売る割合(0〜1、既定は半分。最初の買いの単元数に対する割合)",
        )],
    },
    CallHelp {
        name: "exit4",
        detail: "4段目の売却(任意、exit3 の後に書く)。3段目を売った後で、条件のどれかが真なら一部を売る",
        args: &[(
            "ratio",
            "売る割合(0〜1、既定は半分。最初の買いの単元数に対する割合)",
        )],
    },
    CallHelp {
        name: "select",
        detail: "買い候補の選別(任意)。条件は全部AND",
        args: &[],
    },
    CallHelp {
        name: "universe",
        detail: "母集団の絞り込み(任意)。順位・平均などの横断関数が数える銘柄を絞る。項は全部ANDで、書かなければ全銘柄。項: code_in(1570,1357)・market_in(111,112)・sector_in(3050,3100)・scale_in(core30,large70)・price_min(500)・price_max(5000)",
        args: &[],
    },
    CallHelp {
        name: "chart",
        detail: "銘柄別の確認のグラフに描く線(任意、何本でも書ける。売買の判断には使わない)。引数の式が線、`pane = true` で別段、書かなければ株価に重ねる(価格の式だけ)。真偽の式は印・帯で描く(線と1文に混ぜない)",
        args: &[
            (
                "mark",
                "真偽の式の印: filled(真の日に塗りの印)か hollow(白抜き)",
            ),
            ("band", "真偽の式を帯で描く(true。印も帯も書かなければ帯)"),
            ("bars", "棒で描く式(別段のとき)"),
            ("pane", "true なら別段(株価に重ねず、自分の軸を持つ)"),
            ("axis", "log なら対数軸(別段のとき)"),
            ("hline", "基準線の値(別段のとき、数値)"),
            ("ymin", "軸の下端(別段のとき、数値)"),
            ("ymax", "軸の上端(別段のとき、数値)"),
        ],
    },
];

/// The words a variable may not be called: the statements and their named arguments, the
/// declaration keywords, the position and the value `first` of `start=first`.
const RESERVED_NAMES: [&str; 26] = [
    "entry",
    "exit",
    "exit_held",
    "exit1",
    "exit2",
    "exit3",
    "exit4",
    "select",
    "universe",
    "chart",
    "bars",
    "pane",
    "axis",
    "hline",
    "mark",
    "band",
    "ymin",
    "ymax",
    "score",
    "threshold",
    "signal",
    "ratio",
    "position",
    "first",
    "import",
    "primary",
];

/// A comment, kept apart from the definition: what the screen shows beside the script.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Annotation {
    /// The text after the `#`, trimmed.
    pub text: String,
    /// Where the `#` starts to the end of its line.
    pub span: Span,
    /// Whether code stands before the `#` on its line (a comment after a statement).
    pub trailing: bool,
}

/// `name = expression` of the script.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Variable {
    pub name: String,
    /// The whole statement.
    pub span: Span,
    /// The expression after the `=`.
    pub body: Span,
    /// Whether the expanded expression reads `position` (so only `exit` and `exit1` may use
    /// it).
    pub reads_position: bool,
    /// Whether any later statement uses it.
    pub used: bool,
    /// The text of the `@comment "…"` line(s) just before it (what the screen shows beside
    /// the variable's name). Never part of what the script means.
    pub comment: Option<String>,
    /// The `@label "…"` just before it: the name a `chart(…)` legend shows for it.
    pub label: Option<String>,
    /// The `@color "…"` just before it: the colour a `chart(…)` draws it in (a colour name or
    /// `#rrggbb`, lower case).
    pub color: Option<String>,
}

/// A `use part(…) as prefix` line of a script (docs/spec/strategy.md 部品).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PartUse {
    /// The part's name.
    pub name: String,
    /// The version named with `@`, if one is (else the latest that is not hidden).
    pub version: Option<u32>,
    /// What the script calls it: `prefix.export` reads an export.
    pub prefix: String,
    /// The arguments between the parentheses, as written (`s, N=$w`).
    pub arguments: String,
    /// The whole statement.
    pub span: Span,
}

/// One argument of a call, as the screen draws it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Argument {
    pub call: Call,
    /// The position among the call's conditions (named arguments are not counted).
    pub index: usize,
    /// The variable's name when the argument is a bare variable.
    pub name: Option<String>,
    pub span: Span,
    /// The expression with the variables expanded.
    pub expanded: String,
}

/// One expression of a `chart(…)`: a line or the bars.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChartSeries {
    /// What the legend says: the variable's name when the expression is a bare variable,
    /// otherwise the expression as written.
    pub name: String,
    /// Where the expression is written in the script.
    pub span: Span,
    /// The expression with the variables expanded.
    pub expanded: String,
    /// The `@label` of the variable when the expression is a bare variable that has one: what
    /// the legend says instead of `name`.
    pub label: Option<String>,
    /// The `@color` of that variable, if it has one.
    pub color: Option<String>,
    /// The expression is a hindsight function of `expanded` (`hindsight_min(x, k)` and the like):
    /// `expanded` is then `x`, and the screen's values are made from `x`'s over the window.
    pub hindsight: Option<ChartHindsight>,
}

/// A hindsight function at the outermost of a `chart(…)` expression: the window
/// [t − k, t + k] around each day (the swing columns' definition).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ChartHindsight {
    pub kind: HindsightKind,
    pub k: usize,
}

/// `hindsight_min`, `hindsight_max` (numbers: the window's lowest and highest) and
/// `hindsight_is_min`, `hindsight_is_max` (conditions: the day is the window's lowest or
/// highest, a tie counts).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HindsightKind {
    Min,
    Max,
    IsMin,
    IsMax,
}

impl HindsightKind {
    /// Every hindsight function.
    pub const ALL: [HindsightKind; 4] = [
        HindsightKind::Min,
        HindsightKind::Max,
        HindsightKind::IsMin,
        HindsightKind::IsMax,
    ];

    pub fn name(self) -> &'static str {
        match self {
            HindsightKind::Min => "hindsight_min",
            HindsightKind::Max => "hindsight_max",
            HindsightKind::IsMin => "hindsight_is_min",
            HindsightKind::IsMax => "hindsight_is_max",
        }
    }

    /// The value is true or false (a mark or a band), not a number.
    pub fn is_condition(self) -> bool {
        matches!(self, HindsightKind::IsMin | HindsightKind::IsMax)
    }
}

/// The most days a hindsight window reaches to each side.
pub const MAX_HINDSIGHT_WINDOW: usize = 250;

/// `hindsight_*(x, k)` filling the whole of `text` (parentheses around it aside): the kind, `x`
/// and `k`. `Ok(None)` when `text` has no hindsight function; an error (the message) when one
/// is written anywhere but the outermost, or its arguments are not `x, k` with `k` a whole
/// number of days.
fn split_hindsight(text: &[char]) -> Result<Option<(ChartHindsight, Vec<char>)>, String> {
    let prefix: Vec<char> = qrp_dsl::HINDSIGHT_PREFIX.chars().collect();
    let mentions = |t: &[char]| {
        let mut in_string = false;
        (0..t.len()).any(|i| {
            if t[i] == '"' {
                in_string = !in_string;
            }
            !in_string && t[i..].starts_with(&prefix) && (i == 0 || !is_ident_char(t[i - 1]))
        })
    };
    if !mentions(text) {
        return Ok(None);
    }
    let matching = |t: &[char], open: usize| -> Option<usize> {
        let (mut depth, mut in_string) = (0usize, false);
        for (i, c) in t.iter().enumerate().skip(open) {
            match c {
                '"' => in_string = !in_string,
                '(' if !in_string => depth += 1,
                ')' if !in_string => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        None
    };
    // Parentheses around the whole (a variable's expansion is wrapped in them).
    let mut body: &[char] = text;
    loop {
        let start = body.iter().position(|c| !c.is_whitespace()).unwrap_or(0);
        let end = body
            .iter()
            .rposition(|c| !c.is_whitespace())
            .map_or(0, |i| i + 1);
        body = &body[start..end];
        if body.first() == Some(&'(') && matching(body, 0) == Some(body.len() - 1) {
            body = &body[1..body.len() - 1];
        } else {
            break;
        }
    }
    let name: String = body.iter().take_while(|c| is_ident_char(**c)).collect();
    let kind = HindsightKind::ALL.into_iter().find(|k| k.name() == name);
    let outermost = "`hindsight_*` は後知恵の関数で、`chart(…)` の式の最も外側にだけ、`hindsight_min(式, k)`・`hindsight_max(式, k)`・`hindsight_is_min(式, k)`・`hindsight_is_max(式, k)` の形で書けます（他の式や関数の中には書けません）";
    let Some(kind) = kind else {
        return Err(outermost.to_owned());
    };
    let open = name.chars().count();
    if body.get(open) != Some(&'(') || matching(body, open) != Some(body.len() - 1) {
        return Err(outermost.to_owned());
    }
    let inside = &body[open + 1..body.len() - 1];
    let (mut depth, mut in_string, mut commas) = (0usize, false, Vec::new());
    for (i, c) in inside.iter().enumerate() {
        match c {
            '"' => in_string = !in_string,
            '(' if !in_string => depth += 1,
            ')' if !in_string => depth = depth.saturating_sub(1),
            ',' if !in_string && depth == 0 => commas.push(i),
            _ => {}
        }
    }
    if commas.len() != 1 {
        return Err(format!(
            "`{}` の引数は `(式, k)` の2つです（k は前後に見る日数）",
            kind.name()
        ));
    }
    let x = &inside[..commas[0]];
    let k_text: String = inside[commas[0] + 1..].iter().collect();
    let k = k_text
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|k| (1..=MAX_HINDSIGHT_WINDOW).contains(k))
        .ok_or_else(|| {
            format!(
                "`{}` の k は 1 以上 {MAX_HINDSIGHT_WINDOW} 以下の整数（前後に見る日数）です（`{}` は書けません）",
                kind.name(),
                k_text.trim()
            )
        })?;
    if mentions(x) {
        return Err(outermost.to_owned());
    }
    Ok(Some((ChartHindsight { kind, k }, x.to_vec())))
}

/// A `chart(…)` statement (strategy.md §2.2): the lines and bars the screen draws for an
/// instrument. Not part of the definition: nothing but the trace's screen evaluates it.
#[derive(Clone, PartialEq, Debug)]
pub struct Chart {
    /// The statement.
    pub span: Span,
    /// The positional expressions, drawn as lines.
    pub lines: Vec<ChartSeries>,
    pub bars: Option<ChartSeries>,
    /// A pane of its own (with its own axis) instead of the price chart.
    pub pane: bool,
    pub log: bool,
    pub hline: Option<f64>,
    pub ymin: Option<f64>,
    pub ymax: Option<f64>,
    /// For conditions: the mark drawn on the days a condition is true (`mark = filled | hollow`).
    pub mark: Option<ChartMark>,
    /// For conditions: whether the days are drawn as a band (`band = true | false`); without
    /// `mark` or `band` a condition is drawn as a band.
    pub band: Option<bool>,
}

/// The mark a condition's true days get in a `chart(…)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChartMark {
    Filled,
    Hollow,
}

impl ChartMark {
    pub fn name(self) -> &'static str {
        match self {
            ChartMark::Filled => "filled",
            ChartMark::Hollow => "hollow",
        }
    }
}

impl Chart {
    /// Every expression of the statement, the lines then the bars.
    pub fn series(&self) -> impl Iterator<Item = &ChartSeries> {
        self.lines.iter().chain(self.bars.iter())
    }
}

/// Where a call stands in the script: the statement, its `(` and its `)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CallSite {
    pub call: Call,
    pub span: Span,
    pub open: usize,
    pub close: usize,
}

/// Text with the script span each character comes from.
#[derive(Clone, Default, Debug)]
struct Mapped {
    text: Vec<char>,
    /// (start, end) in `text`, then where in the script: a run copied from the script maps
    /// character by character (`linear`), generated text maps to the span it stands for.
    runs: Vec<Run>,
}

#[derive(Clone, Copy, Debug)]
struct Run {
    start: usize,
    end: usize,
    script: Span,
    linear: bool,
}

impl Mapped {
    fn push_script(&mut self, code: &[char], span: Span) {
        let start = self.text.len();
        self.text.extend_from_slice(&code[span.start..span.end]);
        self.runs.push(Run {
            start,
            end: self.text.len(),
            script: span,
            linear: true,
        });
    }

    fn push_generated(&mut self, text: &str, standing_for: Span) {
        let start = self.text.len();
        self.text.extend(text.chars());
        self.runs.push(Run {
            start,
            end: self.text.len(),
            script: standing_for,
            linear: false,
        });
    }

    fn push_mapped(&mut self, other: &Mapped) {
        let shift = self.text.len();
        self.text.extend_from_slice(&other.text);
        self.runs.extend(other.runs.iter().map(|run| Run {
            start: run.start + shift,
            end: run.end + shift,
            ..*run
        }));
    }

    fn string(&self) -> String {
        self.text.iter().collect()
    }

    /// The script span of one character of the text.
    fn at(&self, index: usize) -> Option<Span> {
        let run = self
            .runs
            .iter()
            .find(|run| run.start <= index && index < run.end)?;
        Some(if run.linear {
            let offset = index - run.start;
            Span::new(run.script.start + offset, run.script.start + offset + 1)
        } else {
            run.script
        })
    }

    fn locate(&self, span: Span) -> Option<Span> {
        let first = self.at(span.start.min(self.text.len().saturating_sub(1)))?;
        let last = self.at(span
            .end
            .saturating_sub(1)
            .max(span.start)
            .min(self.text.len().saturating_sub(1)))?;
        Some(Span::new(
            first.start.min(last.start),
            first.end.max(last.end),
        ))
    }
}

/// The result of lowering a script.
#[derive(Clone, Debug)]
pub struct Lowered {
    /// The `$parameter`, `import`, `snapshot` and `track` lines, expanded, in that order.
    pub declarations: String,
    pub filter: Option<String>,
    pub entry: String,
    pub entry_threshold: Threshold,
    pub selection: Option<String>,
    pub exit: String,
    pub exit_held: Option<String>,
    pub exit1: Option<String>,
    pub exit1_ratio: Option<f64>,
    /// The shares the later stages (`exit2` to `exit4`) sell, in order (a stage written
    /// without `ratio` is `None`: a half); empty without a later stage.
    pub exit_more_ratios: Vec<Option<f64>>,
    pub exit_signal: Option<String>,
    pub exit_threshold: Option<f64>,
    pub variables: Vec<Variable>,
    /// The `use` lines, in the order written.
    pub part_uses: Vec<PartUse>,
    /// The `@comment` written just before a `$parameter` line: the parameter's name and the
    /// comment, in order. A note for the reader; it means nothing to the definition.
    pub parameter_comments: Vec<(String, String)>,
    /// The `@range from..to` written just before a `$parameter` line: the parameter's name
    /// and the two numbers as written, in order. The range a search varies the parameter
    /// over; it means nothing to the definition.
    pub parameter_ranges: Vec<(String, String, String)>,
    pub arguments: Vec<Argument>,
    pub annotations: Vec<Annotation>,
    pub call_sites: Vec<CallSite>,
    /// The `chart(…)` statements, in the order written.
    pub charts: Vec<Chart>,
    /// The value of each named argument (`score = …`, `threshold = …`) as written.
    pub named_values: Vec<(Call, String, Span)>,
    declarations_map: Mapped,
    role_maps: Vec<(Role, Mapped)>,
}

/// The names of the `$parameter`s an expression's text reads.
fn parameter_names_in(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '$' {
            let name: String = chars[at + 1..]
                .iter()
                .take_while(|c| c.is_alphanumeric() || **c == '_')
                .collect();
            at += 1 + name.chars().count();
            if !name.is_empty() {
                found.push(name);
            }
        } else {
            at += 1;
        }
    }
    found
}

impl Lowered {
    /// The definition the script lowers to.
    pub fn definition(&self) -> Definition {
        Definition {
            declarations: self.declarations.clone(),
            filter: self.filter.clone(),
            entry: self.entry.clone(),
            selection: self.selection.clone(),
            exit: self.exit.clone(),
            exit_held: self.exit_held.clone(),
            exit1: self.exit1.clone(),
            exit_signal: self.exit_signal.clone(),
            exit_threshold: self.exit_threshold,
            entry_threshold: self.entry_threshold.clone(),
            exit1_ratio: self.exit1_ratio,
            exit_more_ratios: self.exit_more_ratios.clone(),
            chart_reads: self.chart_only_parameters(),
        }
    }

    /// The parameters a `chart(…)` reads that no role, snapshot or threshold reads (what
    /// [`Definition::chart_reads`] says). A parameter that a role reads is not in it, so a
    /// script whose charts read only such parameters lowers to the definition it always did.
    fn chart_only_parameters(&self) -> Vec<String> {
        let mut charted: BTreeSet<String> = BTreeSet::new();
        for chart in &self.charts {
            for series in chart.series() {
                charted.extend(parameter_names_in(&series.expanded));
            }
        }
        if charted.is_empty() {
            return Vec::new();
        }
        let mut read: BTreeSet<String> = BTreeSet::new();
        // The declarations' own `$name: value` lines are not reads; a snapshot's expression is.
        for line in self.declarations.lines() {
            if !line.trim_start().starts_with('$') {
                read.extend(parameter_names_in(line));
            }
        }
        for text in [
            Some(&self.entry),
            self.filter.as_ref(),
            self.selection.as_ref(),
            Some(&self.exit),
            self.exit_held.as_ref(),
            self.exit1.as_ref(),
            self.exit_signal.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            read.extend(parameter_names_in(text));
        }
        if let Threshold::Parameter(name) = &self.entry_threshold {
            read.insert(name.clone());
        }
        let declared: BTreeSet<String> = self
            .declarations
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix('$'))
            .map(|rest| {
                rest.chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect()
            })
            .collect();
        charted
            .into_iter()
            .filter(|name| declared.contains(name) && !read.contains(name))
            .collect()
    }

    /// Where a span of a role's expression (`None`: of the declarations) of the lowered
    /// definition lies in the script.
    pub fn locate(&self, role: Option<Role>, span: Span) -> Option<Span> {
        match role {
            None => self.declarations_map.locate(span),
            Some(role) => self
                .role_maps
                .iter()
                .find(|(r, _)| *r == role)?
                .1
                .locate(span),
        }
    }

    /// Where the value of the named argument `name` of `call` is written in the script.
    pub fn named_span(&self, call: Call, name: &str) -> Option<Span> {
        self.named_values
            .iter()
            .find(|(c, n, _)| *c == call && n == name)
            .map(|(_, _, span)| *span)
    }

    /// For each term text of the lowered expression of `calls` (the pieces a trace tells apart:
    /// the `&`-separated conditions of `entry`, the `|`-separated reasons of `exit`; the Exit a
    /// held position is decided by is `exit` and `exit_held` together), the argument it comes
    /// from; `None` when the texts are not what the arguments lower to (a Feature call
    /// expanded, say), so that no term is given a wrong name.
    pub fn assign_terms(&self, calls: &[Call], texts: &[String]) -> Option<Vec<&Argument>> {
        let squeeze = |text: &str| -> String {
            let mut text: String = text.split_whitespace().collect();
            // One pair of parentheses around the whole text is not part of the term.
            while text.starts_with('(') && text.ends_with(')') && {
                let chars: Vec<char> = text.chars().collect();
                let mut depth = 0usize;
                chars.iter().enumerate().all(|(i, c)| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    depth > 0 || i == chars.len() - 1
                })
            } {
                text = text[1..text.len() - 1].to_owned();
            }
            text
        };
        let mut out: Vec<&Argument> = Vec::new();
        for call in calls {
            let split = matches!(call, Call::Entry | Call::Select);
            for argument in self.arguments.iter().filter(|a| a.call == *call) {
                let pieces = if split {
                    split_top(&argument.expanded, '&')
                } else {
                    vec![argument.expanded.clone()]
                };
                for piece in pieces {
                    if squeeze(texts.get(out.len())?) != squeeze(&piece) {
                        return None;
                    }
                    out.push(argument);
                }
            }
        }
        (out.len() == texts.len()).then_some(out)
    }

    /// The variables nothing uses.
    pub fn unused(&self) -> impl Iterator<Item = &Variable> {
        self.variables.iter().filter(|v| !v.used)
    }
}

// ---------------------------------------------------------------- scanning

pub(crate) fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

pub(crate) fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The attributes the script can write on a variable (strategy.md §2.2).
pub(crate) const ATTRIBUTE_COMMENT: &str = "comment";
const ATTRIBUTE_LABEL: &str = "label";
const ATTRIBUTE_COLOR: &str = "color";

/// The longest `@label` text, in characters.
const LABEL_MAX_CHARS: usize = 40;

/// The colour names `@color` takes (the screen draws each in a tone tuned for light and dark).
pub const COLOR_NAMES: [&str; 12] = [
    "purple", "green", "magenta", "teal", "slate", "olive", "gray", "red", "gold", "blue",
    "orange", "black",
];

/// A colour as `@color` writes it, in its canonical form: a name, or `#rrggbb` in lower case.
fn color_of(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if COLOR_NAMES.contains(&lower.as_str()) {
        return Some(lower);
    }
    let digits = lower.strip_prefix('#')?;
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit())).then_some(lower)
}

/// The longest `@comment` text, in characters.
const COMMENT_MAX_CHARS: usize = 200;

fn not_a_variable(span: Span) -> ScriptDiagnostic {
    refuse(
        "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        "属性の行の次は変数の定義です（`@comment` は `$parameter` の行の前にも書けます。直後の文が変数でありません）",
        span,
    )
}

/// The attribute of a parameter that is not a text: `@range from..to`.
pub(crate) const ATTRIBUTE_RANGE: &str = "range";

/// The two numbers of a line `@range from..to` as written, the first less than the second;
/// `None` when the line is not of that shape.
pub(crate) fn range_numbers(code: &[char], span: Span) -> Option<(String, String)> {
    let (_, end) = word(code, Span::new(span.start + 1, span.end));
    let rest = trimmed(code, Span::new(end, span.end));
    let written: String = code[rest.start..rest.end].iter().collect();
    let (from, to) = written.split_once("..")?;
    let (from, to) = (from.trim(), to.trim());
    let number = |value: &str| {
        let digits = value.strip_prefix('-').unwrap_or(value);
        (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .then(|| value.parse::<f64>().ok())
            .flatten()
            .filter(|v| v.is_finite())
    };
    match (number(from), number(to)) {
        (Some(low), Some(high)) if low < high => Some((from.to_owned(), to.to_owned())),
        _ => None,
    }
}

fn range_target(span: Span) -> ScriptDiagnostic {
    refuse(
        "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        "`@range` の行の次は、数の `$parameter: 数` の行です（その数を探すときの範囲です）",
        span,
    )
}

/// An attribute line `@name "text"`: the attribute and its text.
pub(crate) fn attribute(
    code: &[char],
    span: Span,
) -> Result<(&'static str, String), ScriptDiagnostic> {
    let (name, name_end) = word(code, Span::new(span.start + 1, span.end));
    let attribute = match name.as_str() {
        ATTRIBUTE_COMMENT => ATTRIBUTE_COMMENT,
        ATTRIBUTE_LABEL => ATTRIBUTE_LABEL,
        ATTRIBUTE_COLOR => ATTRIBUTE_COLOR,
        _ => {
            return Err(refuse(
                "STRATEGY_SCRIPT_ATTRIBUTE_UNKNOWN",
                format!(
                    "`@{name}` は知らない属性です（書けるのは `@comment \"…\"`・`@label \"…\"`・`@color \"…\"` と、`$parameter` の前の `@range 小さい数..大きい数` です）"
                ),
                span,
            ));
        }
    };
    let bad_value = |why: &str| {
        refuse(
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
            format!("`@{attribute}` の値は1行の文字列 `\"…\"` です（{why}）"),
            span,
        )
    };
    let open = skip_blanks(code, name_end, span.end);
    if code.get(open) != Some(&'"') || open >= span.end {
        return Err(bad_value("`\"` で始まっていません"));
    }
    let Some(close) = (open + 1..span.end).find(|k| code[*k] == '"') else {
        return Err(bad_value("閉じる `\"` がありません"));
    };
    if close + 1 != span.end {
        return Err(bad_value("文字列の後ろに余分な文字があります"));
    }
    let text: String = code[open + 1..close].iter().collect();
    let text = text.trim();
    if text.is_empty() {
        return Err(bad_value("空です"));
    }
    if attribute == ATTRIBUTE_COLOR {
        return color_of(text)
            .map(|color| (attribute, color))
            .ok_or_else(|| {
                bad_value(&format!(
                    "色の名前（{}）か `#rrggbb` です",
                    COLOR_NAMES.join("・")
                ))
            });
    }
    let limit = if attribute == ATTRIBUTE_LABEL {
        LABEL_MAX_CHARS
    } else {
        COMMENT_MAX_CHARS
    };
    if text.chars().count() > limit {
        return Err(bad_value(&format!("{limit}文字までです")));
    }
    Ok((attribute, text.to_owned()))
}

/// The script with every comment blanked to spaces (offsets stay), and the comments.
pub(crate) fn strip_comments(script: &[char]) -> (Vec<char>, Vec<Annotation>) {
    let mut code = script.to_vec();
    let mut annotations = Vec::new();
    let mut in_string = false;
    let mut line_has_code = false;
    let mut i = 0;
    while i < script.len() {
        let c = script[i];
        if c == '\n' {
            in_string = false;
            line_has_code = false;
        } else if in_string {
            if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            line_has_code = true;
        } else if c == '#' {
            let end = script[i..]
                .iter()
                .position(|c| *c == '\n')
                .map_or(script.len(), |p| i + p);
            let text: String = script[i + 1..end].iter().collect();
            annotations.push(Annotation {
                text: text.trim().to_owned(),
                span: Span::new(i, end),
                trailing: line_has_code,
            });
            for blank in &mut code[i..end] {
                *blank = ' ';
            }
            i = end;
            continue;
        } else if !c.is_whitespace() {
            line_has_code = true;
        }
        i += 1;
    }
    (code, annotations)
}

/// One statement: a run of the code that ends at a line end outside parentheses.
pub(crate) fn statements(code: &[char]) -> Result<Vec<Span>, ScriptDiagnostic> {
    let mut out = Vec::new();
    let (mut depth, mut in_string) = (0usize, false);
    let mut start = 0;
    let mut open_at = 0;
    for i in 0..=code.len() {
        let c = code.get(i).copied();
        match c {
            Some('"') => in_string = !in_string,
            Some('(') if !in_string => {
                if depth == 0 {
                    open_at = i;
                }
                depth += 1;
            }
            Some(')') if !in_string => {
                depth = depth.checked_sub(1).ok_or_else(|| {
                    refuse(
                        "STRATEGY_SCRIPT_PARENTHESIS",
                        "対応する `(` のない `)` があります",
                        Span::new(i, i + 1),
                    )
                })?;
            }
            Some('\n') => in_string = false,
            _ => {}
        }
        let ends = c.is_none() || (c == Some('\n') && depth == 0);
        if ends {
            let span = trimmed(code, Span::new(start, i));
            if span.start < span.end {
                out.push(span);
            }
            start = i + 1;
        }
    }
    if depth > 0 {
        return Err(refuse(
            "STRATEGY_SCRIPT_PARENTHESIS",
            "`(` が閉じられていません",
            Span::new(open_at, open_at + 1),
        ));
    }
    Ok(out)
}

pub(crate) fn trimmed(code: &[char], span: Span) -> Span {
    let mut start = span.start;
    let mut end = span.end;
    while start < end && code[start].is_whitespace() {
        start += 1;
    }
    while end > start && code[end - 1].is_whitespace() {
        end -= 1;
    }
    Span::new(start, end)
}

/// The first word of the span and where it ends.
pub(crate) fn word(code: &[char], span: Span) -> (String, usize) {
    let mut end = span.start;
    while end < span.end && is_ident_char(code[end]) {
        end += 1;
    }
    (code[span.start..end].iter().collect(), end)
}

pub(crate) fn skip_blanks(code: &[char], mut at: usize, end: usize) -> usize {
    while at < end && code[at].is_whitespace() {
        at += 1;
    }
    at
}

/// `=` alone (not `==`, `<=`, `>=`, `!=`) at `at`.
pub(crate) fn is_assignment(code: &[char], at: usize, end: usize) -> bool {
    at < end && code[at] == '=' && !(at + 1 < end && code[at + 1] == '=')
}

/// The pieces of a span split at the commas outside parentheses and strings.
pub(crate) fn split_arguments(code: &[char], span: Span) -> Vec<Span> {
    let mut out = Vec::new();
    let (mut depth, mut in_string) = (0usize, false);
    let mut start = span.start;
    for i in span.start..span.end {
        match code[i] {
            '"' => in_string = !in_string,
            '(' if !in_string => depth += 1,
            ')' if !in_string => depth = depth.saturating_sub(1),
            ',' if !in_string && depth == 0 => {
                out.push(trimmed(code, Span::new(start, i)));
                start = i + 1;
            }
            _ => {}
        }
    }
    let last = trimmed(code, Span::new(start, span.end));
    if last.start < last.end || !out.is_empty() {
        out.push(last);
    }
    out
}

/// Whether the text has a `|` outside parentheses and strings.
fn has_top_level_pipe(text: &[char]) -> bool {
    let (mut depth, mut in_string) = (0usize, false);
    for c in text {
        match c {
            '"' => in_string = !in_string,
            '(' if !in_string => depth += 1,
            ')' if !in_string => depth = depth.saturating_sub(1),
            '|' if !in_string && depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// Whether the expanded text reads `position.<field>`.
fn reads_position(text: &[char]) -> bool {
    let (mut in_string, mut i) = (false, 0);
    while i < text.len() {
        let c = text[i];
        if c == '"' {
            in_string = !in_string;
        } else if !in_string && is_ident_start(c) && (i == 0 || !is_ident_char(text[i - 1])) {
            let end = (i..text.len())
                .find(|k| !is_ident_char(text[*k]))
                .unwrap_or(text.len());
            let name: String = text[i..end].iter().collect();
            let preceded_by_dot = text[..i].iter().rev().find(|c| !c.is_whitespace()) == Some(&'.');
            if name == qrp_dsl::POSITION && !preceded_by_dot {
                return true;
            }
            i = end;
            continue;
        }
        i += 1;
    }
    false
}

// ---------------------------------------------------------------- lowering

struct Defined {
    mapped: Mapped,
}

struct Context<'a> {
    code: &'a [char],
    variables: BTreeMap<String, Defined>,
    /// The `use` lines by prefix, and the statement each is in.
    uses: BTreeMap<String, (PartUse, usize)>,
    /// Every variable name of the script and the statement it is defined in, so that a use
    /// before the definition is told.
    all: &'a BTreeMap<String, usize>,
    used: Vec<String>,
    /// The `@label` and `@color` of each variable defined so far (for the chart legends).
    styles: BTreeMap<String, (Option<String>, Option<String>)>,
}

impl Context<'_> {
    /// The span as a mapped text with the variables used in it expanded; `current` is the
    /// index of the statement it belongs to.
    fn expand(&mut self, span: Span, current: usize) -> Result<Mapped, ScriptDiagnostic> {
        let code = self.code;
        // An argument that is just a variable is its expression, with no parentheses.
        if let Some(name) = bare_name(code, span, self.all) {
            if self.all[&name] >= current {
                return Err(refuse(
                    "STRATEGY_SCRIPT_USE_BEFORE_DEFINITION",
                    format!("変数 `{name}` は、定義より前の行では使えません"),
                    span,
                ));
            }
            if !self.used.contains(&name) {
                self.used.push(name.clone());
            }
            return Ok(self.variables[&name].mapped.clone());
        }
        let mut out = Mapped::default();
        let mut copied_from = span.start;
        let mut i = span.start;
        let mut in_string = false;
        while i < span.end {
            let c = code[i];
            if c == '"' {
                in_string = !in_string;
                i += 1;
                continue;
            }
            if in_string {
                i += 1;
                continue;
            }
            if c.is_ascii_digit() {
                while i < span.end
                    && (code[i].is_ascii_alphanumeric() || code[i] == '_' || code[i] == '.')
                {
                    i += 1;
                }
                continue;
            }
            if !is_ident_start(c) {
                i += 1;
                continue;
            }
            let start = i;
            while i < span.end && is_ident_char(code[i]) {
                i += 1;
            }
            let name: String = code[start..i].iter().collect();
            let before = code[span.start..start]
                .iter()
                .rev()
                .find(|c| !c.is_whitespace())
                .copied();
            let after = skip_blanks(code, i, span.end);
            let next = code.get(after).copied().filter(|_| after < span.end);
            // `prefix.export`: an export of a part the script `use`s, written as the call that
            // stands for it (docs/spec/strategy.md 部品; the expansion is the Feature call's).
            if let Some((used, at)) = self.uses.get(&name)
                && !matches!(before, Some('$' | '.'))
                && matches!(next, Some('.'))
            {
                let dot = after;
                let export_start = dot + 1;
                let mut export_end = export_start;
                while export_end < span.end && is_ident_char(code[export_end]) {
                    export_end += 1;
                }
                let export: String = code[export_start..export_end].iter().collect();
                let here = Span::new(start, export_end.max(i));
                if *at >= current {
                    return Err(refuse(
                        "STRATEGY_SCRIPT_USE_BEFORE_DEFINITION",
                        format!("部品の別名 `{name}` は、`use` の行より前では使えません"),
                        here,
                    ));
                }
                if !qrp_feature::parts::is_part_name(&export) {
                    return Err(refuse(
                        "STRATEGY_SCRIPT_PART_EXPORT",
                        format!("`{name}.` の後には、部品が公開する名前を書きます"),
                        here,
                    ));
                }
                let version = used.version.map(|v| format!("@{v}")).unwrap_or_default();
                let call = format!(
                    "{}{version}({})",
                    qrp_feature::parts::call_name(&used.name, &export),
                    used.arguments
                );
                out.push_script(code, Span::new(copied_from, start));
                out.push_generated(&call, here);
                copied_from = export_end;
                i = export_end;
                continue;
            }
            let is_variable = self.all.contains_key(&name)
                && !matches!(before, Some('$' | '.'))
                && !matches!(next, Some('(' | '.' | '@'))
                && !is_assignment(code, after, span.end);
            if !is_variable {
                continue;
            }
            if self.all[&name] >= current {
                return Err(refuse(
                    "STRATEGY_SCRIPT_USE_BEFORE_DEFINITION",
                    format!("変数 `{name}` は、定義より前の行では使えません"),
                    Span::new(start, i),
                ));
            }
            let defined = &self.variables[&name];
            out.push_script(code, Span::new(copied_from, start));
            out.push_generated("(", Span::new(start, i));
            out.push_mapped(&defined.mapped);
            out.push_generated(")", Span::new(start, i));
            copied_from = i;
            if !self.used.contains(&name) {
                self.used.push(name);
            }
        }
        out.push_script(code, Span::new(copied_from, span.end));
        Ok(out)
    }
}

/// A bare variable name that fills the span.
fn bare_name(code: &[char], span: Span, all: &BTreeMap<String, usize>) -> Option<String> {
    let (name, end) = word(code, span);
    (end == span.end && !name.is_empty() && all.contains_key(&name)).then_some(name)
}

/// Lowers a script. The first refusal ends it (the screen shows one at a time, as the
/// declarations' checker does).
/// The text of `span`, trimmed.
fn trimmed_text(code: &[char], span: Span) -> String {
    code[span.start..span.end]
        .iter()
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `use part[@version](arguments) as prefix`.
fn parse_use(code: &[char], span: Span) -> Result<PartUse, ScriptDiagnostic> {
    let bad = |message: &str| refuse("STRATEGY_SCRIPT_PART_USE", message.to_owned(), span);
    let shape = "`use 部品名(入力の別名, 名前=値, …) as 別名` の形で書きます（版を固定するなら `部品名@2(…)`）";
    let (_, use_end) = word(code, span);
    let name_start = skip_blanks(code, use_end, span.end);
    let (name, mut at) = word(code, Span::new(name_start, span.end));
    if !qrp_feature::parts::is_part_name(&name) {
        return Err(bad(shape));
    }
    let mut version = None;
    if code.get(at) == Some(&'@') && at < span.end {
        let digits: String = code[at + 1..span.end]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        version = digits.parse::<u32>().ok().filter(|v| *v >= 1);
        if version.is_none() {
            return Err(bad("版は `部品名@2(…)` のように正の整数で書きます"));
        }
        at += 1 + digits.len();
    }
    if code.get(at) != Some(&'(') || at >= span.end {
        return Err(bad(shape));
    }
    let (mut depth, mut close) = (0usize, None);
    for (k, c) in code.iter().enumerate().take(span.end).skip(at) {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(k);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = close else {
        return Err(bad(shape));
    };
    let arguments: String = code[at + 1..close].iter().collect::<String>();
    let arguments = arguments.split_whitespace().collect::<Vec<_>>().join(" ");
    let rest = trimmed_text(code, Span::new(close + 1, span.end));
    let Some(prefix) = rest.strip_prefix("as").map(str::trim) else {
        return Err(bad(shape));
    };
    if prefix.is_empty()
        || !prefix.chars().next().is_some_and(is_ident_start)
        || !prefix.chars().all(is_ident_char)
    {
        return Err(bad(shape));
    }
    Ok(PartUse {
        name,
        version,
        prefix: prefix.to_owned(),
        arguments,
        span,
    })
}

/// A script's import line carries no population clause (`markets`, `sectors`, `scales`,
/// `price`): the population is `universe(…)`'s (docs/spec/dsl.md §5).
fn check_import_clause(code: &[char], span: Span) -> Result<(), ScriptDiagnostic> {
    let text = trimmed_text(code, span);
    let words: Vec<&str> = text.split_whitespace().collect();
    let after_alias = match words.as_slice() {
        ["import", "primary", _, "as", _, rest @ ..] | ["import", _, "as", _, rest @ ..] => rest,
        _ => return Ok(()),
    };
    match after_alias.first() {
        Some(word) if matches!(*word, "markets" | "sectors" | "scales" | "price") => Err(refuse(
            "STRATEGY_UNIVERSE_CLAUSE",
            format!(
                "import 行の `{word}` の節は書けません。母集団の絞り込みは `universe(…)` に書きます（例: `universe(market_in(111,112), price_max(5000))`）"
            ),
            span,
        )),
        _ => Ok(()),
    }
}

/// A dynamic term of a `universe(…)` call: written in the script, or a static term with a
/// parameter lowered to the condition it stands for (and the term it came from).
enum UniverseTerm {
    Written(Span),
    Lowered(String, Span),
}

/// The clauses (`markets 111 sectors 3050 …`) of the lowered import line for the arguments of
/// a `universe(…)` call, and the spans of its other arguments (conditions of the data, which
/// the declarations carry as `universe <condition>` lines). An argument is a static term —
/// `market_in(111,112)`, `sector_in(3050,3100)`, `scale_in(core30,large70)`, `price_min(500)`,
/// `price_max(5000)`, at most once each — or any other condition.
///
/// A static term whose arguments name a `$parameter` (`market_in($m)`, `price_max($p)`) cannot be
/// a clause (the clause is fixed when the script is read, the parameter's value when it runs):
/// it is lowered to the same condition written out (`alias.market_code == $m`,
/// `alias.close <= $p`), a dynamic term, which is evaluated with the parameter's value of the
/// run (docs/spec/dsl.md). `alias` is the primary import's.
fn lower_universe(
    code: &[char],
    span: Span,
    alias: Option<&str>,
) -> Result<(String, Vec<UniverseTerm>), ScriptDiagnostic> {
    use qrp_dsl::{CodeSet, MarketSet, PriceBand, Restriction, ScaleSet, SectorSet};
    let bad = |message: String, at: Span| refuse("STRATEGY_UNIVERSE_TERM", message, at);
    let open = (span.start..span.end)
        .find(|k| code[*k] == '(')
        .expect("a call opens");
    if code[span.end - 1] != ')' {
        return Err(refuse(
            "STRATEGY_SCRIPT_CALL",
            "`universe(…)` は `)` で終わります",
            span,
        ));
    }
    let inside = Span::new(open + 1, span.end - 1);
    let (mut markets, mut sectors, mut scales) = (None, None, None);
    let mut named = None;
    let (mut lo, mut hi): (Option<f64>, Option<f64>) = (None, None);
    let mut dynamic: Vec<UniverseTerm> = Vec::new();
    // The terms written with a parameter count as the term they stand for (once each).
    let (mut markets_param, mut lo_param, mut hi_param) = (false, false, false);
    let pieces = split_arguments(code, inside);
    for piece in &pieces {
        let text = trimmed_text(code, *piece);
        if text.is_empty() {
            if pieces.len() == 1 {
                continue;
            }
            return Err(refuse("STRATEGY_SCRIPT_ARGUMENT", "引数が空です", *piece));
        }
        let static_term = text
            .split_once('(')
            .filter(|(name, _)| UNIVERSE_TERMS.contains(&name.trim()));
        let Some((name, rest)) = static_term else {
            dynamic.push(UniverseTerm::Written(*piece));
            continue;
        };
        let Some(body) = rest.strip_suffix(')') else {
            return Err(bad(format!("`{text}` は `)` で終わります"), *piece));
        };
        let items: Vec<String> = body
            .split(',')
            .map(|i| i.trim().trim_matches('"').trim().to_owned())
            .collect();
        let once = |taken: bool| -> Result<(), ScriptDiagnostic> {
            if taken {
                Err(bad(
                    format!("`{}(…)` は1つだけ書けます", name.trim()),
                    *piece,
                ))
            } else {
                Ok(())
            }
        };
        let number = |items: &[String]| -> Result<f64, ScriptDiagnostic> {
            match items {
                [one] => one
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .ok_or_else(|| {
                        bad(
                            format!("`{}(…)` には0より大きい数（円）を1つ書きます", name.trim()),
                            *piece,
                        )
                    }),
                _ => Err(bad(
                    format!("`{}(…)` には数を1つ書きます", name.trim()),
                    *piece,
                )),
            }
        };
        if items.iter().any(|i| i.is_empty()) {
            return Err(bad(format!("`{text}` に空の値があります"), *piece));
        }
        if items.iter().any(|i| i.starts_with('$')) {
            let name = name.trim();
            let alias = alias.ok_or_else(|| {
                refuse(
                    "STRATEGY_UNIVERSE_NO_PRIMARY",
                    "`universe(…)` は、primary の import 行（`import primary …`）がある script にだけ書けます",
                    *piece,
                )
            })?;
            let parameter = |item: &str| -> Result<String, ScriptDiagnostic> {
                let name = item.strip_prefix('$').unwrap_or_default();
                if !name.is_empty() && name.chars().all(is_ident_char) {
                    Ok(format!("${name}"))
                } else {
                    Err(bad(
                        format!("`{item}` は parameter の名前（`$` と英数字・_）ではありません"),
                        *piece,
                    ))
                }
            };
            let condition = match name {
                "market_in" => {
                    once(markets.is_some() || markets_param)?;
                    markets_param = true;
                    let mut any = Vec::new();
                    for item in &items {
                        let value = if item.starts_with('$') {
                            parameter(item)?
                        } else if item.parse::<u32>().is_ok_and(|c| matches!(c, 111..=113)) {
                            item.clone()
                        } else {
                            return Err(bad(
                                "`market_in(…)` には 111（プライム）・112（スタンダード）・113（グロース）か、それを値にする parameter を書きます".into(),
                                *piece,
                            ));
                        };
                        any.push(format!("{alias}.market_code == {value}"));
                    }
                    format!("({})", any.join(" | "))
                }
                "price_min" | "price_max" if items.len() == 1 => {
                    let (taken, op) = if name == "price_min" {
                        (&mut lo_param, ">=")
                    } else {
                        (&mut hi_param, "<=")
                    };
                    once(
                        *taken
                            || (name == "price_min" && lo.is_some())
                            || (name == "price_max" && hi.is_some()),
                    )?;
                    *taken = true;
                    format!("({alias}.close {op} {})", parameter(&items[0])?)
                }
                "price_min" | "price_max" => {
                    return Err(bad(
                        format!("`{name}(…)` には数を1つ（または parameter を1つ）書きます"),
                        *piece,
                    ));
                }
                _ => {
                    return Err(bad(
                        format!(
                            "`{name}(…)` には parameter は書けません（`market_in`・`price_min`・`price_max` だけ）"
                        ),
                        *piece,
                    ));
                }
            };
            dynamic.push(UniverseTerm::Lowered(condition, *piece));
            continue;
        }
        match name.trim() {
            "code_in" => {
                once(named.is_some())?;
                let refs: Vec<&str> = items.iter().map(String::as_str).collect();
                named = Some(CodeSet::from_codes(&refs).ok_or_else(|| {
                    bad(
                        format!(
                            "`code_in(…)` には銘柄コード（4文字。数字と英大文字）を1〜{}個書きます",
                            CodeSet::MAX
                        ),
                        *piece,
                    )
                })?);
            }
            "market_in" => {
                once(markets.is_some() || markets_param)?;
                let codes: Result<Vec<u32>, _> = items.iter().map(|i| i.parse::<u32>()).collect();
                markets = Some(
                    codes
                        .ok()
                        .and_then(|codes| MarketSet::from_codes(&codes))
                        .ok_or_else(|| {
                            bad(
                                "`market_in(…)` には 111（プライム）・112（スタンダード）・113（グロース）を書きます".into(),
                                *piece,
                            )
                        })?,
                );
            }
            "sector_in" => {
                once(sectors.is_some())?;
                let refs: Vec<&str> = items.iter().map(String::as_str).collect();
                sectors = Some(SectorSet::from_codes(&refs).ok_or_else(|| {
                    bad(
                        "`sector_in(…)` には東証33業種のコード（`0050`〜`9050` の4桁）を書きます"
                            .into(),
                        *piece,
                    )
                })?);
            }
            "scale_in" => {
                once(scales.is_some())?;
                let refs: Vec<&str> = items.iter().map(String::as_str).collect();
                scales = Some(ScaleSet::from_words(&refs).ok_or_else(|| {
                    bad(
                        "`scale_in(…)` には core30・large70・mid400・small1・small2 を書きます"
                            .into(),
                        *piece,
                    )
                })?);
            }
            "price_min" => {
                once(lo.is_some() || lo_param)?;
                lo = Some(number(&items)?);
            }
            "price_max" => {
                once(hi.is_some() || hi_param)?;
                hi = Some(number(&items)?);
            }
            _ => unreachable!("a static term"),
        }
    }
    let band = if lo.is_none() && hi.is_none() {
        PriceBand::NONE
    } else {
        PriceBand::new(lo, hi).ok_or_else(|| {
            bad(
                "`price_min` が `price_max` より大きくなっています".into(),
                span,
            )
        })?
    };
    let restriction = Restriction {
        codes: named.unwrap_or(CodeSet::ALL),
        markets: markets.unwrap_or(MarketSet::ALL),
        sectors: sectors.unwrap_or(SectorSet::ALL),
        scales: scales.unwrap_or(ScaleSet::ALL),
        band,
    };
    Ok((restriction.text().unwrap_or_default(), dynamic))
}

pub fn lower(script: &str) -> Result<Lowered, ScriptDiagnostic> {
    // A script of another market has no roles of this one (docs/spec/strategy.md §2.2a):
    // every run of the stock market's refuses it here.
    if crate::fx_script::is_fx(script) {
        return Err(refuse(
            crate::fx_script::MARKET_FX,
            "このStrategyはFXの足で動きます（market(fx, …)）。日本株の試算・運用・練習・QQLでは使えません。QQLの fx_trial に strategy を書いて試算します",
            Span::new(0, 0),
        ));
    }
    lower_with(script, false)
}

/// [`lower`], where `before_split` lets `exit(…)` read the position (a script written before the
/// Exit was split in two: only [`split_exit`] lowers so).
fn lower_with(script: &str, before_split: bool) -> Result<Lowered, ScriptDiagnostic> {
    let chars: Vec<char> = script.chars().collect();
    let (code, annotations) = strip_comments(&chars);
    let spans = statements(&code)?;

    // The first pass: what each statement is, and the names it defines.
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Parameter,
        Import,
        Snapshot,
        Track,
        Variable,
        /// `use part(…) as prefix`.
        Use,
        Call(Call),
        /// `@name value`: applies to the variable that follows it, nothing else.
        Attribute,
    }
    let mut kinds = Vec::new();
    // The attributes written since the last statement, and the comment each variable got.
    let mut pending: Vec<(&'static str, String, Span)> = Vec::new();
    let mut comments: BTreeMap<usize, String> = BTreeMap::new();
    let mut labels: BTreeMap<usize, String> = BTreeMap::new();
    let mut colors: BTreeMap<usize, String> = BTreeMap::new();
    let mut variable_names: BTreeMap<String, usize> = BTreeMap::new();
    let mut taken: Vec<(String, &'static str)> = Vec::new();
    let mut part_uses: Vec<(PartUse, usize)> = Vec::new();
    let mut parameter_ranges: Vec<(String, String, String)> = Vec::new();
    // The `@range` written since the last statement, and where it is.
    let mut ranged: Option<((String, String), Span)> = None;
    let mut parameter_comments: Vec<(String, String)> = Vec::new();
    for (index, span) in spans.iter().enumerate() {
        let first = code[span.start];
        let (name, name_end) = word(&code, *span);
        let after = skip_blanks(&code, name_end, span.end);
        let opens = code.get(after) == Some(&'(') && after < span.end;
        let kind = if first == '@'
            && word(&code, Span::new(span.start + 1, span.end)).0 == ATTRIBUTE_RANGE
        {
            if ranged.is_some() {
                return Err(refuse(
                    "STRATEGY_SCRIPT_ATTRIBUTE_DUPLICATE",
                    "`@range` が同じ parameter に2回書かれています",
                    *span,
                ));
            }
            let numbers = range_numbers(&code, *span).ok_or_else(|| {
                refuse(
                    "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
                    "`@range` は `@range 小さい数..大きい数` と書きます（例 `@range 5..30`）",
                    *span,
                )
            })?;
            ranged = Some((numbers, *span));
            Kind::Attribute
        } else if first == '@' {
            let (attribute, value) = attribute(&code, *span)?;
            if pending.iter().any(|(n, _, _)| *n == attribute) {
                return Err(refuse(
                    "STRATEGY_SCRIPT_ATTRIBUTE_DUPLICATE",
                    format!("`@{attribute}` が同じ変数に2回書かれています"),
                    *span,
                ));
            }
            pending.push((attribute, value, *span));
            Kind::Attribute
        } else if first == '$' {
            let (parameter, _) = word(&code, Span::new(span.start + 1, span.end));
            taken.push((parameter, "parameter"));
            Kind::Parameter
        } else if name == "import" {
            if let Some(at) = (span.start..span.end.saturating_sub(3))
                .find(|k| code[*k..*k + 4] == [' ', 'a', 's', ' '])
            {
                let (alias, _) = word(
                    &code,
                    Span::new(skip_blanks(&code, at + 4, span.end), span.end),
                );
                taken.push((alias, "import alias"));
            }
            Kind::Import
        } else if name == SNAPSHOT || name == TRACK {
            let (declared, _) = word(
                &code,
                Span::new(skip_blanks(&code, name_end, span.end), span.end),
            );
            taken.push((
                declared,
                if name == SNAPSHOT {
                    "snapshot"
                } else {
                    "track"
                },
            ));
            if name == SNAPSHOT {
                Kind::Snapshot
            } else {
                Kind::Track
            }
        } else if opens
            && matches!(
                name.as_str(),
                "entry"
                    | "exit"
                    | "exit_held"
                    | "exit1"
                    | "exit2"
                    | "exit3"
                    | "exit4"
                    | "select"
                    | "universe"
                    | "chart"
            )
        {
            Kind::Call(match name.as_str() {
                "entry" => Call::Entry,
                "exit" => Call::Exit,
                "exit_held" => Call::ExitHeld,
                "exit1" => Call::Exit1,
                "exit2" => Call::Exit2,
                "exit3" => Call::Exit3,
                "exit4" => Call::Exit4,
                "chart" => Call::Chart,
                "universe" => Call::Universe,
                _ => Call::Select,
            })
        } else if name == "use" && !is_assignment(&code, after, span.end) {
            let used = parse_use(&code, *span)?;
            if part_uses.iter().any(|(u, _)| u.prefix == used.prefix) {
                return Err(refuse(
                    "STRATEGY_SCRIPT_PART_USE",
                    format!("部品の別名 `{}` が2回使われています", used.prefix),
                    *span,
                ));
            }
            part_uses.push((used, index));
            Kind::Use
        } else if is_ident_start(first) && is_assignment(&code, after, span.end) {
            if variable_names.contains_key(&name) {
                return Err(refuse(
                    "STRATEGY_SCRIPT_VARIABLE",
                    format!("変数 `{name}` が2回定義されています"),
                    *span,
                ));
            }
            variable_names.insert(name.clone(), index);
            Kind::Variable
        } else {
            return Err(refuse(
                "STRATEGY_SCRIPT_STATEMENT",
                "script の行は `$parameter: …`、`import …`、`snapshot 名前 = 式`、`track 名前 = …`、`変数 = 式`、`entry(…)`、`exit(…)`、`exit_held(…)`、`exit1(…)`、`select(…)`、`chart(…)` のどれかです",
                *span,
            ));
        };
        if kind != Kind::Attribute
            && let Some(((from, to), at)) = ranged.take()
        {
            // The range of a number: a parameter whose value is one.
            let numeric = kind == Kind::Parameter
                && code[span.start..span.end]
                    .iter()
                    .position(|c| *c == ':')
                    .is_some_and(|colon| {
                        code[span.start + colon + 1..span.end]
                            .iter()
                            .collect::<String>()
                            .trim()
                            .parse::<f64>()
                            .is_ok()
                    });
            if !numeric {
                return Err(range_target(at));
            }
            let (name, _) = word(&code, Span::new(span.start + 1, span.end));
            parameter_ranges.push((name, from, to));
        }
        if kind == Kind::Parameter && !pending.is_empty() {
            // A parameter takes a `@comment` only (a label and a colour are for what a
            // `chart(…)` draws).
            if let Some((_, _, at)) = pending.iter().find(|(n, _, _)| *n != ATTRIBUTE_COMMENT) {
                return Err(refuse(
                    "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
                    "`$parameter` の前に書ける属性は `@comment` だけです（`@label`・`@color` は chart の変数用です）",
                    *at,
                ));
            }
            let (name, _) = word(&code, Span::new(span.start + 1, span.end));
            if let Some((_, value, _)) = pending.drain(..).next() {
                parameter_comments.push((name, value));
            }
        }
        if kind != Kind::Attribute && !pending.is_empty() {
            if kind != Kind::Variable {
                return Err(not_a_variable(pending[0].2));
            }
            for (attribute, value, _) in pending.drain(..) {
                match attribute {
                    ATTRIBUTE_COMMENT => {
                        comments.insert(index, value);
                    }
                    ATTRIBUTE_LABEL => {
                        labels.insert(index, value);
                    }
                    ATTRIBUTE_COLOR => {
                        colors.insert(index, value);
                    }
                    other => unreachable!("attribute `{other}` is not read"),
                }
            }
        }
        kinds.push(kind);
    }
    if let Some((_, _, span)) = pending.first() {
        return Err(not_a_variable(*span));
    }
    if let Some((_, at)) = ranged {
        return Err(range_target(at));
    }
    for (name, span_index) in &variable_names {
        let span = spans[*span_index];
        let reserved = RESERVED_ALIASES.contains(&name.as_str())
            || RESERVED_NAMES.contains(&name.as_str())
            || name == WHEN
            || name == SNAPSHOT
            || name == TRACK
            || Function::from_name(name).is_some();
        if reserved {
            return Err(refuse(
                "STRATEGY_SCRIPT_NAME_COLLISION",
                format!("`{name}` は予約語・関数名なので変数名に使えません"),
                span,
            ));
        }
        if let Some((_, what)) = taken.iter().find(|(n, _)| n == name) {
            return Err(refuse(
                "STRATEGY_SCRIPT_NAME_COLLISION",
                format!("変数 `{name}` は、同じ名前の{what}と重なります"),
                span,
            ));
        }
    }

    for (used, index) in &part_uses {
        let reserved = RESERVED_ALIASES.contains(&used.prefix.as_str())
            || RESERVED_NAMES.contains(&used.prefix.as_str())
            || used.prefix == WHEN
            || used.prefix == SNAPSHOT
            || used.prefix == TRACK
            || used.prefix == "use"
            || Function::from_name(&used.prefix).is_some();
        let other = taken
            .iter()
            .find(|(n, _)| *n == used.prefix)
            .map(|(_, what)| *what)
            .or_else(|| variable_names.contains_key(&used.prefix).then_some("変数"));
        if reserved || other.is_some() {
            return Err(refuse(
                "STRATEGY_SCRIPT_NAME_COLLISION",
                match other {
                    Some(what) => format!(
                        "部品の別名 `{}` は、同じ名前の{what}と重なります",
                        used.prefix
                    ),
                    None => format!(
                        "`{}` は予約語・関数名なので部品の別名に使えません",
                        used.prefix
                    ),
                },
                spans[*index],
            ));
        }
    }

    // The population the `universe(…)` call restricts the primary import to, as the clauses
    // of the lowered import line (read before the import line is lowered).
    let mut universe_clause: Option<String> = None;
    let mut universe_terms: Vec<UniverseTerm> = Vec::new();
    for (span, kind) in spans.iter().zip(&kinds) {
        if *kind != Kind::Call(Call::Universe) {
            continue;
        }
        if universe_clause.is_some() {
            return Err(refuse(
                "STRATEGY_SCRIPT_CALL",
                "`universe(…)` は1つだけ書けます",
                *span,
            ));
        }
        let alias = spans.iter().zip(&kinds).find_map(|(span, kind)| {
            (*kind == Kind::Import)
                .then(|| trimmed_text(&code, *span))
                .and_then(|text| {
                    let words: Vec<&str> = text.split_whitespace().collect();
                    match words.as_slice() {
                        ["import", "primary", _, "as", alias, ..] => Some((*alias).to_owned()),
                        _ => None,
                    }
                })
        });
        let (clause, terms) = lower_universe(&code, *span, alias.as_deref())?;
        universe_clause = Some(clause);
        universe_terms = terms;
    }
    if universe_clause.is_some()
        && !spans.iter().zip(&kinds).any(|(span, kind)| {
            *kind == Kind::Import && trimmed_text(&code, *span).starts_with("import primary")
        })
    {
        let span = spans[kinds
            .iter()
            .position(|k| *k == Kind::Call(Call::Universe))
            .unwrap_or(0)];
        return Err(refuse(
            "STRATEGY_UNIVERSE_NO_PRIMARY",
            "`universe(…)` は、primary の import 行（`import primary …`）がある script にだけ書けます",
            span,
        ));
    }

    // The second pass, in order: expand and collect.
    let mut context = Context {
        code: &code,
        variables: BTreeMap::new(),
        uses: part_uses
            .iter()
            .map(|(u, index)| (u.prefix.clone(), (u.clone(), *index)))
            .collect(),
        all: &variable_names,
        used: Vec::new(),
        styles: BTreeMap::new(),
    };
    let mut parameters = Mapped::default();
    let mut imports = Mapped::default();
    let mut snapshots = Mapped::default();
    let mut tracks = Mapped::default();
    let mut variables: Vec<Variable> = Vec::new();
    let mut arguments: Vec<Argument> = Vec::new();
    let mut named_values: Vec<(Call, String, Span)> = Vec::new();
    let mut calls: Vec<(Call, Span)> = Vec::new();
    let mut call_sites: Vec<CallSite> = Vec::new();
    let mut charts: Vec<Chart> = Vec::new();
    let mut parts: BTreeMap<&'static str, Mapped> = BTreeMap::new();
    let mut entry_threshold: Option<Threshold> = None;
    let mut exit_threshold: Option<f64> = None;
    let mut stage_ratios: [Option<f64>; 4] = [None; 4];
    let mut has_score = false;
    for (index, (span, kind)) in spans.iter().zip(&kinds).enumerate() {
        match kind {
            Kind::Parameter | Kind::Import => {
                let target = if *kind == Kind::Parameter {
                    &mut parameters
                } else {
                    &mut imports
                };
                if !target.text.is_empty() {
                    target.push_generated("\n", *span);
                }
                if *kind == Kind::Import {
                    check_import_clause(&code, *span)?;
                }
                target.push_script(&code, *span);
                if *kind == Kind::Import
                    && let Some(clause) = universe_clause.as_ref().filter(|c| !c.is_empty())
                    && trimmed_text(&code, *span).starts_with("import primary")
                {
                    target.push_generated(&format!(" {clause}"), *span);
                }
            }
            Kind::Snapshot | Kind::Track => {
                let expanded = context.expand(*span, index)?;
                let target = if *kind == Kind::Snapshot {
                    &mut snapshots
                } else {
                    &mut tracks
                };
                if !target.text.is_empty() {
                    target.push_generated("\n", *span);
                }
                target.push_mapped(&expanded);
            }
            Kind::Variable => {
                let (name, name_end) = word(&code, *span);
                let equals = skip_blanks(&code, name_end, span.end);
                let body = trimmed(&code, Span::new(equals + 1, span.end));
                if body.start >= body.end {
                    return Err(refuse(
                        "STRATEGY_SCRIPT_VARIABLE",
                        format!("変数 `{name}` の式がありません"),
                        *span,
                    ));
                }
                let mapped = context.expand(body, index)?;
                let reads = reads_position(&mapped.text);
                variables.push(Variable {
                    name: name.clone(),
                    span: *span,
                    body,
                    reads_position: reads,
                    used: false,
                    comment: comments.remove(&index),
                    label: labels.remove(&index),
                    color: colors.remove(&index),
                });
                let style = variables.last().expect("just pushed");
                context
                    .styles
                    .insert(name.clone(), (style.label.clone(), style.color.clone()));
                context.variables.insert(name, Defined { mapped });
            }
            Kind::Attribute | Kind::Use => {}
            Kind::Call(Call::Chart) => {
                let open = (span.start..span.end)
                    .find(|k| code[*k] == '(')
                    .expect("a call opens");
                if code[span.end - 1] != ')' {
                    return Err(refuse(
                        "STRATEGY_SCRIPT_CALL",
                        "`chart(…)` は `)` で終わります",
                        *span,
                    ));
                }
                if charts.len() >= MAX_CHARTS {
                    return Err(refuse(
                        "STRATEGY_SCRIPT_CHART",
                        format!("`chart(…)` は{MAX_CHARTS}つまで書けます"),
                        *span,
                    ));
                }
                call_sites.push(CallSite {
                    call: Call::Chart,
                    span: *span,
                    open,
                    close: span.end - 1,
                });
                let chart = lower_chart(&code, *span, open, &mut context, index)?;
                let total: usize = charts
                    .iter()
                    .chain([&chart])
                    .map(|c| c.series().count())
                    .sum();
                if total > MAX_CHART_SERIES {
                    return Err(refuse(
                        "STRATEGY_SCRIPT_CHART",
                        format!("`chart(…)` の線と棒は合わせて{MAX_CHART_SERIES}本まで書けます"),
                        *span,
                    ));
                }
                charts.push(chart);
            }
            // The static terms were read before the second pass (the lowered import line holds
            // them); the other terms are conditions of the data, one `universe <condition>`
            // line each in the declarations (docs/spec/dsl.md §5).
            Kind::Call(Call::Universe) => {
                for term in &universe_terms {
                    let (at, expanded) = match term {
                        UniverseTerm::Written(at) => (*at, Some(context.expand(*at, index)?)),
                        UniverseTerm::Lowered(_, at) => (*at, None),
                    };
                    if let Some(expanded) = &expanded
                        && expanded.text.contains(&'\n')
                    {
                        return Err(refuse(
                            "STRATEGY_UNIVERSE_TERM",
                            "`universe(…)` の1つの項は1行に書きます",
                            at,
                        ));
                    }
                    if !imports.text.is_empty() {
                        imports.push_generated("\n", at);
                    }
                    imports.push_generated("universe ", at);
                    match (term, &expanded) {
                        (_, Some(expanded)) => imports.push_mapped(expanded),
                        (UniverseTerm::Lowered(condition, _), None) => {
                            imports.push_generated(condition, at);
                        }
                        _ => unreachable!("a written term is expanded"),
                    }
                }
            }
            Kind::Call(call) => {
                if calls.iter().any(|(c, _)| c == call) {
                    return Err(refuse(
                        "STRATEGY_SCRIPT_CALL",
                        format!("`{}(…)` は1つだけ書けます", call.name()),
                        *span,
                    ));
                }
                calls.push((*call, *span));
                let open = (span.start..span.end)
                    .find(|k| code[*k] == '(')
                    .expect("a call opens");
                if code[span.end - 1] != ')' {
                    return Err(refuse(
                        "STRATEGY_SCRIPT_CALL",
                        format!("`{}(…)` は `)` で終わります", call.name()),
                        *span,
                    ));
                }
                call_sites.push(CallSite {
                    call: *call,
                    span: *span,
                    open,
                    close: span.end - 1,
                });
                let inside = Span::new(open + 1, span.end - 1);
                let mut conditions: Vec<Mapped> = Vec::new();
                let mut condition_spans: Vec<Span> = Vec::new();
                let mut named: Vec<(String, Span, Mapped)> = Vec::new();
                for piece in split_arguments(&code, inside) {
                    if piece.start >= piece.end {
                        if split_arguments(&code, inside).len() == 1 {
                            continue;
                        }
                        return Err(refuse(
                            "STRATEGY_SCRIPT_ARGUMENT",
                            "引数が空です",
                            Span::new(piece.start, piece.start.max(inside.start) + 1),
                        ));
                    }
                    let (key, key_end) = word(&code, piece);
                    let after = skip_blanks(&code, key_end, piece.end);
                    if !key.is_empty()
                        && is_ident_start(code[piece.start])
                        && is_assignment(&code, after, piece.end)
                    {
                        if !call.named().contains(&key.as_str()) {
                            return Err(refuse(
                                "STRATEGY_SCRIPT_ARGUMENT",
                                format!(
                                    "`{}(…)` に名前つき引数 `{key}` はありません（{}）",
                                    call.name(),
                                    if call.named().is_empty() {
                                        "なし".to_owned()
                                    } else {
                                        call.named().join("・")
                                    }
                                ),
                                piece,
                            ));
                        }
                        if named.iter().any(|(k, _, _)| *k == key) {
                            return Err(refuse(
                                "STRATEGY_SCRIPT_ARGUMENT",
                                format!("`{key}` が2回書かれています"),
                                piece,
                            ));
                        }
                        let value = trimmed(&code, Span::new(after + 1, piece.end));
                        if value.start >= value.end {
                            return Err(refuse(
                                "STRATEGY_SCRIPT_ARGUMENT",
                                format!("`{key}` の値がありません"),
                                piece,
                            ));
                        }
                        named.push((key, value, context.expand(value, index)?));
                    } else {
                        conditions.push(context.expand(piece, index)?);
                        condition_spans.push(piece);
                    }
                }
                // The conditions: a bare variable is named; `entry` and `select` may not
                // read the position.
                for (k, (mapped, piece)) in conditions.iter().zip(&condition_spans).enumerate() {
                    let name = bare_name(&code, *piece, &variable_names);
                    if *call != Call::ExitHeld
                        && call.stage().is_none()
                        && !(before_split && *call == Call::Exit)
                        && reads_position(&mapped.text)
                    {
                        return Err(refuse(
                            "DSL_POSITION_CONTEXT_ROLE",
                            if *call == Call::Exit {
                                format!(
                                    "`position` を読む式は `exit(…)` には置けません（`exit` は保有していない銘柄の買いも止める市場の条件です）。保有中だけの条件は `exit_held(…)` に書きます（`exit` の{}番目）",
                                    k + 1
                                )
                            } else {
                                format!(
                                    "`position` を読む式は `exit_held(…)`・`exit1(…)`〜`exit4(…)` の引数にだけ置けます（`{}` の{}番目）",
                                    call.name(),
                                    k + 1
                                )
                            },
                            *piece,
                        ));
                    }
                    arguments.push(Argument {
                        call: *call,
                        index: k,
                        name,
                        span: *piece,
                        expanded: mapped.string(),
                    });
                }
                let joiner = if matches!(call, Call::Entry | Call::Select) {
                    " & "
                } else {
                    " | "
                };
                let mut joined = Mapped::default();
                for (k, (mapped, piece)) in conditions.iter().zip(&condition_spans).enumerate() {
                    if k > 0 {
                        joined.push_generated(joiner, *piece);
                    }
                    // An `exit` argument is one reason to sell, so one with a `|` of its own
                    // stays one term of the Exit (it is put in parentheses); an argument of the
                    // others is put in parentheses only when a `|` would otherwise bind
                    // looser than the `&` that joins it to another condition.
                    let wrap = has_top_level_pipe(&mapped.text)
                        && (joiner == " | " || conditions.len() > 1);
                    if wrap {
                        joined.push_generated("(", *piece);
                    }
                    joined.push_mapped(mapped);
                    if wrap {
                        joined.push_generated(")", *piece);
                    }
                }
                let key = call.name();
                parts.insert(key, joined);
                for (name, value, mapped) in named {
                    named_values.push((*call, name.clone(), value));
                    let text = mapped.string();
                    let text = text.trim();
                    match (*call, name.as_str()) {
                        (Call::Entry, "score") => {
                            has_score = true;
                            parts.insert("score", mapped);
                        }
                        (Call::Entry, "threshold") => {
                            let threshold = text
                                .parse::<f64>()
                                .ok()
                                .map(Threshold::Value)
                                .or_else(|| Threshold::parse_reference(text));
                            entry_threshold = Some(threshold.ok_or_else(|| {
                                refuse(
                                    "STRATEGY_ENTRY_THRESHOLD_REFERENCE",
                                    "threshold は数値、または `$名前` です",
                                    value,
                                )
                            })?);
                        }
                        (Call::Exit, "signal") => {
                            parts.insert("signal", mapped);
                        }
                        (Call::Exit, "threshold") => {
                            exit_threshold = Some(text.parse::<f64>().map_err(|_| {
                                refuse(
                                    "STRATEGY_EXIT_THRESHOLD_RANGE",
                                    "threshold は数値です",
                                    value,
                                )
                            })?);
                        }
                        (call, "ratio") if call.stage().is_some() => {
                            let stage = call.stage().unwrap_or(1);
                            stage_ratios[stage - 1] = Some(text.parse::<f64>().map_err(|_| {
                                refuse("STRATEGY_EXIT1_RATIO", "ratio は数値です", value)
                            })?);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    for variable in &mut variables {
        variable.used = context.used.contains(&variable.name);
    }

    let entry_call = calls.iter().find(|(c, _)| *c == Call::Entry);
    let Some((_, entry_span)) = entry_call else {
        return Err(refuse(
            "STRATEGY_SCRIPT_ENTRY_REQUIRED",
            "`entry(…)` の行が必要です（条件がなければ `entry()`）",
            Span::new(0, 0),
        ));
    };
    let exit_present = calls
        .iter()
        .any(|(c, _)| matches!(*c, Call::Exit | Call::ExitHeld));
    if !exit_present {
        return Err(refuse(
            "STRATEGY_SCRIPT_EXIT_REQUIRED",
            "`exit(…)` か `exit_held(…)` の行が必要です",
            Span::new(0, 0),
        ));
    }
    if has_score && entry_threshold.is_none() {
        return Err(refuse(
            "STRATEGY_ENTRY_THRESHOLD_REFERENCE",
            "score を書いたときは threshold も書きます",
            *entry_span,
        ));
    }
    if !has_score && entry_threshold.is_some() {
        return Err(refuse(
            "STRATEGY_ENTRY_THRESHOLD_REFERENCE",
            "threshold は score と一緒に書きます",
            *entry_span,
        ));
    }

    // The declarations: parameters, imports, snapshots, tracks.
    let mut declarations = Mapped::default();
    for block in [&parameters, &imports, &snapshots, &tracks] {
        if block.text.is_empty() {
            continue;
        }
        if !declarations.text.is_empty() {
            declarations.push_generated("\n", Span::new(0, 0));
        }
        declarations.push_mapped(block);
    }

    let take = |parts: &mut BTreeMap<&'static str, Mapped>, key: &'static str| -> Option<Mapped> {
        parts.remove(key).filter(|m| !m.text.is_empty())
    };
    let filter = take(&mut parts, "entry");
    let selection = take(&mut parts, "select");
    let exit = take(&mut parts, "exit");
    let exit_held = take(&mut parts, "exit_held");
    let exit1 = take(&mut parts, "exit1");
    let later = [
        take(&mut parts, "exit2"),
        take(&mut parts, "exit3"),
        take(&mut parts, "exit4"),
    ];
    // The stages written, in order: a stage needs the one before it.
    let stages = 1 + later.iter().take_while(|m| m.is_some()).count();
    if let Some(k) = later.iter().skip(stages - 1).position(|m| m.is_some()) {
        let at = stages - 1 + k;
        let call = [Call::Exit2, Call::Exit3, Call::Exit4][at];
        let span = calls
            .iter()
            .find(|(c, _)| *c == call)
            .map_or(Span::new(0, 0), |(_, span)| *span);
        return Err(refuse(
            "STRATEGY_EXIT_STAGE_ORDER",
            format!(
                "`{}(…)` は、その前の段 `exit{}(…)` を書いたときに書けます（段は1つずつ順に売ります）",
                call.name(),
                at + 1
            ),
            span,
        ));
    }
    if exit1.is_none() && stages > 1 {
        let span = calls
            .iter()
            .find(|(c, _)| *c == Call::Exit2)
            .map_or(Span::new(0, 0), |(_, span)| *span);
        return Err(refuse(
            "STRATEGY_EXIT_STAGE_ORDER",
            "`exit2(…)` は、`exit1(…)` を書いたときに書けます（段は1つずつ順に売ります）",
            span,
        ));
    }
    // With later stages, each stage's conditions hold only once the stages before it are sold
    // (`position.stage`, the number of stages sold): the stages are one `exit1` role, whose
    // value is the condition of the stage next to sell.
    let exit1 = if stages > 1 {
        let mut combined = Mapped::default();
        let first = exit1.as_ref();
        for (k, mapped) in std::iter::once(first)
            .chain(later.iter().map(Option::as_ref))
            .take(stages)
            .enumerate()
        {
            let Some(mapped) = mapped else { continue };
            let standing = mapped.at(0).unwrap_or(Span::new(0, 0));
            if k > 0 {
                combined.push_generated(" | ", standing);
            }
            // A `|` between the stage's conditions needs parentheses to bind inside the `&`.
            let wrap = has_top_level_pipe(&mapped.text);
            combined.push_generated(
                &format!("position.stage == {k} & {}", if wrap { "(" } else { "" }),
                standing,
            );
            combined.push_mapped(mapped);
            if wrap {
                combined.push_generated(")", standing);
            }
        }
        Some(combined)
    } else {
        exit1
    };
    let score = take(&mut parts, "score");
    let signal = take(&mut parts, "signal");
    let string_of = |m: &Option<Mapped>| m.as_ref().map(Mapped::string);

    let mut role_maps: Vec<(Role, Mapped)> = Vec::new();
    for (role, mapped) in [
        (Role::Filter, &filter),
        (Role::Selection, &selection),
        (Role::Exit, &exit),
        (Role::ExitHeld, &exit_held),
        (Role::Exit1, &exit1),
        (Role::Entry, &score),
        (Role::ExitSignal, &signal),
    ] {
        if let Some(mapped) = mapped {
            role_maps.push((role, mapped.clone()));
        }
    }

    Ok(Lowered {
        declarations: declarations.string(),
        filter: string_of(&filter),
        entry: string_of(&score).unwrap_or_default(),
        entry_threshold: entry_threshold.unwrap_or(Threshold::Value(OMITTED_SIGNAL_THRESHOLD)),
        selection: string_of(&selection),
        exit: string_of(&exit).unwrap_or_default(),
        exit_held: string_of(&exit_held),
        exit1: string_of(&exit1),
        exit1_ratio: stage_ratios[0],
        exit_more_ratios: stage_ratios[1..stages].to_vec(),
        exit_signal: string_of(&signal),
        exit_threshold,
        variables,
        part_uses: part_uses.into_iter().map(|(u, _)| u).collect(),
        parameter_comments,
        parameter_ranges,
        arguments,
        annotations,
        call_sites,
        charts,
        named_values,
        declarations_map: declarations,
        role_maps,
    })
}

/// The most `chart(…)` statements a script writes, and the most lines and bars in all of them
/// (the screen draws each, and the trace evaluates each).
const MAX_CHARTS: usize = 8;
const MAX_CHART_SERIES: usize = 24;

/// One `chart(…)` statement (`open` is its `(`): the positional expressions are the lines, the
/// named arguments `bars`, `pane`, `axis`, `hline`, `ymin`, `ymax`, `mark` and `band` as strategy.md §2.2 says.
fn lower_chart(
    code: &[char],
    span: Span,
    open: usize,
    context: &mut Context<'_>,
    index: usize,
) -> Result<Chart, ScriptDiagnostic> {
    let bad = |message: String, at: Span| refuse("STRATEGY_SCRIPT_CHART", message, at);
    let inside = Span::new(open + 1, span.end - 1);
    let pieces = split_arguments(code, inside);
    let mut chart = Chart {
        span,
        lines: Vec::new(),
        bars: None,
        pane: false,
        log: false,
        hline: None,
        ymin: None,
        ymax: None,
        mark: None,
        band: None,
    };
    let mut seen: Vec<String> = Vec::new();
    let series = |context: &mut Context<'_>, at: Span| -> Result<ChartSeries, ScriptDiagnostic> {
        let mapped = context.expand(at, index)?;
        if reads_position(&mapped.text) {
            return Err(refuse(
                "DSL_POSITION_CONTEXT_ROLE",
                "`position` を読む式は `exit_held(…)`・`exit1(…)` の引数にだけ置けます（`chart(…)` は保有と関係なく描きます）",
                at,
            ));
        }
        let variable = bare_name(code, at, context.all);
        let style = variable
            .as_ref()
            .and_then(|v| context.styles.get(v).cloned())
            .unwrap_or_default();
        let name = variable.unwrap_or_else(|| code[at.start..at.end].iter().collect::<String>());
        let (hindsight, expanded) = match split_hindsight(&mapped.text) {
            Ok(None) => (None, mapped.string()),
            Ok(Some((hindsight, inner))) => (Some(hindsight), inner.into_iter().collect()),
            Err(message) => return Err(refuse("STRATEGY_SCRIPT_CHART", message, at)),
        };
        Ok(ChartSeries {
            name: name.split_whitespace().collect::<Vec<_>>().join(" "),
            span: at,
            expanded,
            label: style.0,
            color: style.1,
            hindsight,
        })
    };
    for piece in &pieces {
        if piece.start >= piece.end {
            if pieces.len() == 1 {
                continue;
            }
            return Err(bad(
                "引数が空です".into(),
                Span::new(piece.start, piece.start.max(inside.start) + 1),
            ));
        }
        let (key, key_end) = word(code, *piece);
        let after = skip_blanks(code, key_end, piece.end);
        if key.is_empty()
            || !is_ident_start(code[piece.start])
            || !is_assignment(code, after, piece.end)
        {
            chart.lines.push(series(context, *piece)?);
            continue;
        }
        if !Call::Chart.named().contains(&key.as_str()) {
            return Err(bad(
                format!(
                    "`chart(…)` に名前つき引数 `{key}` はありません（{}）",
                    Call::Chart.named().join("・")
                ),
                *piece,
            ));
        }
        if seen.contains(&key) {
            return Err(bad(format!("`{key}` が2回書かれています"), *piece));
        }
        seen.push(key.clone());
        let value = trimmed(code, Span::new(after + 1, piece.end));
        if value.start >= value.end {
            return Err(bad(format!("`{key}` の値がありません"), *piece));
        }
        let text: String = code[value.start..value.end].iter().collect();
        let number = |what: &str| -> Result<f64, ScriptDiagnostic> {
            text.parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    bad(
                        format!("`{what}` は数値です（`{text}` は書けません）"),
                        value,
                    )
                })
        };
        match key.as_str() {
            "bars" => chart.bars = Some(series(context, value)?),
            "pane" => {
                chart.pane = match text.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(bad("`pane` は true か false です".into(), value)),
                }
            }
            "axis" => {
                chart.log = match text.as_str() {
                    "log" => true,
                    "linear" => false,
                    _ => return Err(bad("`axis` は log か linear です".into(), value)),
                }
            }
            "mark" => {
                chart.mark = Some(match text.as_str() {
                    "filled" => ChartMark::Filled,
                    "hollow" => ChartMark::Hollow,
                    _ => return Err(bad("`mark` は filled か hollow です".into(), value)),
                })
            }
            "band" => {
                chart.band = Some(match text.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(bad("`band` は true か false です".into(), value)),
                })
            }
            "hline" => chart.hline = Some(number("hline")?),
            "ymin" => chart.ymin = Some(number("ymin")?),
            _ => chart.ymax = Some(number("ymax")?),
        }
    }
    if chart.lines.is_empty() && chart.bars.is_none() {
        return Err(bad(
            "`chart(…)` には描く式が1つ要ります（例 `chart(ema_fast, ema_slow)`）".into(),
            span,
        ));
    }
    if !chart.pane {
        // Beside the price there is one axis, the price's.
        for (name, set) in [
            ("bars", chart.bars.is_some()),
            ("hline", chart.hline.is_some()),
            ("axis", chart.log),
            ("ymin", chart.ymin.is_some()),
            ("ymax", chart.ymax.is_some()),
        ] {
            if set {
                return Err(bad(
                    format!(
                        "`{name}` は別段（`pane = true`）のときに書けます（株価に重ねる線は株価の軸を使います）"
                    ),
                    span,
                ));
            }
        }
    }
    if chart.band == Some(false) && chart.mark.is_none() {
        return Err(bad(
            "`band = false` だけでは何も描きません（`mark = filled` か `mark = hollow` を書きます）".into(),
            span,
        ));
    }
    if let (Some(low), Some(high)) = (chart.ymin, chart.ymax)
        && low >= high
    {
        return Err(bad("`ymin` は `ymax` より小さい値です".into(), span));
    }
    Ok(chart)
}

// ---------------------------------------------------------------- lifting

/// The pieces of an expression split at the top-level `separator` (`&` or `|`), outside
/// parentheses and strings; the whole expression when it has none.
fn split_top(text: &str, separator: char) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let (mut depth, mut in_string) = (0usize, false);
    let mut pieces = Vec::new();
    let mut start = 0;
    for (i, c) in chars.iter().enumerate() {
        match c {
            '"' => in_string = !in_string,
            '(' if !in_string => depth += 1,
            ')' if !in_string => depth = depth.saturating_sub(1),
            c if *c == separator && !in_string && depth == 0 => {
                pieces.push(chars[start..i].iter().collect::<String>());
                start = i + 1;
            }
            _ => {}
        }
    }
    pieces.push(chars[start..].iter().collect());
    pieces
        .into_iter()
        .map(|piece| piece.trim().to_owned())
        .collect()
}

fn has_top_level(text: &str, operator: char) -> bool {
    split_top(text, operator).len() > 1
}

/// The terms of a definition's Exit: those of the market (`exit`'s `|` terms that read no
/// position) and those read only while held (the `exit` terms that read the position, then
/// the `exit_held` ones).
fn exit_terms(definition: &Definition) -> (Vec<String>, Vec<String>) {
    let mut market: Vec<String> = Vec::new();
    let mut held: Vec<String> = Vec::new();
    if !definition.exit.trim().is_empty() {
        for term in split_top(definition.exit.trim(), '|') {
            let chars: Vec<char> = term.chars().collect();
            if reads_position(&chars) {
                held.push(term);
            } else {
                market.push(term);
            }
        }
    }
    if let Some(text) = definition
        .exit_held
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        held.extend(split_top(text, '|'));
    }
    (market, held)
}

/// The definition with the terms of its `exit` that read the position moved to `exit_held`
/// (what a copy written before the split means; nothing else is touched).
pub fn move_held_terms(definition: &Definition) -> Definition {
    let (market, held) = exit_terms(definition);
    Definition {
        exit: market.join(" | "),
        exit_held: (!held.is_empty()).then(|| held.join(" | ")),
        ..definition.clone()
    }
}

/// The script that lowers to `definition` (the roles it has): the declarations as they are,
/// the Filter split at its top-level `&` into the arguments of `entry`, the Exit split at its
/// top-level `|` into those of `exit`. No variable and no comment is made up. This is how a
/// version saved before scripts is turned into one, and how a test writes a script from
/// the roles.
pub fn lift(definition: &Definition) -> String {
    let mut out = String::new();
    let declarations = definition.declarations.trim();
    // The population clause of the import line is the script's `universe(…)` line.
    let declarations = match clause_to_universe(declarations) {
        Ok(Some((written, _, _))) => written,
        _ => declarations.to_owned(),
    };
    if !declarations.is_empty() {
        out.push_str(&declarations);
        out.push_str("\n\n");
    }
    let mut entry: Vec<String> = Vec::new();
    if let Some(filter) = definition
        .filter
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
    {
        // `a & b | c` is `(a & b) | c`: split at `&` only when no `|` is at the top level.
        if has_top_level(filter, '|') {
            entry.push(filter.to_owned());
        } else {
            entry.extend(split_top(filter, '&'));
        }
    }
    if !definition.omits_signal() {
        entry.push(format!("score = {}", definition.entry.trim()));
        entry.push(format!(
            "threshold = {}",
            match &definition.entry_threshold {
                Threshold::Value(v) => v.to_string(),
                Threshold::Parameter(name) => format!("${name}"),
            }
        ));
    }
    out.push_str(&format!("entry({})\n", entry.join(", ")));
    if let Some(selection) = definition
        .selection
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!("select({selection})\n"));
    }
    // A version written before the Exit was split in two: each `|` term that reads the
    // position is an `exit_held` (it never stopped a buy), the others stay the Exit of the
    // market (strategy.md §4.5).
    let (mut exit, held) = exit_terms(definition);
    if let Some(signal) = definition
        .exit_signal
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        exit.push(format!("signal = {signal}"));
        if let Some(threshold) = definition.exit_threshold {
            exit.push(format!("threshold = {threshold}"));
        }
    }
    if !exit.is_empty() || held.is_empty() {
        out.push_str(&format!("exit({})\n", exit.join(", ")));
    }
    if !held.is_empty() {
        out.push_str(&format!("exit_held({})\n", held.join(", ")));
    }
    if let Some(exit1) = definition
        .exit1
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        let mut args = split_top(exit1, '|');
        if let Some(ratio) = definition.exit1_ratio {
            args.push(format!("ratio = {ratio}"));
        }
        out.push_str(&format!("exit1({})\n", args.join(", ")));
    }
    out
}

/// The definition as the script of it lowers: the terms of its `exit` that read the position are
/// its `exit_held` (a definition written before the Exit was split in two, as the tests and
/// the conversion of saved versions write it).
pub fn split_held(definition: &Definition) -> Definition {
    match lower(&lift(definition)) {
        Ok(lowered) => lowered.definition(),
        Err(_) => definition.clone(),
    }
}

// ------------------------------------------------- the population clauses to `universe(…)`

/// What [`move_clause_to_universe`] did to a script saved with a population clause on its
/// import line.
#[derive(Clone, Debug, PartialEq)]
pub struct UniverseMove {
    /// The script written again.
    pub script: String,
    /// The `universe(…)` line that was added.
    pub universe: String,
    /// What the old clause restricted the population to (the written script lowers to it).
    pub restriction: qrp_dsl::Restriction,
}

/// The terms a `universe(…)` call takes (the population of the script).
pub const UNIVERSE_TERMS: [&str; 6] = [
    "code_in",
    "market_in",
    "sector_in",
    "scale_in",
    "price_min",
    "price_max",
];

/// The terms of a `universe(…)` call that say `restriction`.
fn universe_terms(restriction: qrp_dsl::Restriction) -> Vec<String> {
    let mut terms = Vec::new();
    if let Some(codes) = restriction.codes.text() {
        terms.push(format!("code_in({codes})"));
    }
    if !restriction.markets.is_all() {
        let codes: Vec<String> = restriction
            .markets
            .codes()
            .iter()
            .map(u32::to_string)
            .collect();
        terms.push(format!("market_in({})", codes.join(",")));
    }
    if !restriction.sectors.is_all() {
        terms.push(format!(
            "sector_in({})",
            restriction.sectors.codes().join(",")
        ));
    }
    if !restriction.scales.is_all() {
        terms.push(format!(
            "scale_in({})",
            restriction.scales.words().join(",")
        ));
    }
    if let Some(lo) = restriction.band.lo() {
        terms.push(format!("price_min({lo})"));
    }
    if let Some(hi) = restriction.band.hi() {
        terms.push(format!("price_max({hi})"));
    }
    terms
}

/// The script with the population clause of its `import primary` line taken off and a
/// `universe(…)` line after it, the `universe(…)` line, and what the clause restricted the
/// population to; `None` when the script has no clause. Not lowered or checked.
fn clause_to_universe(
    script: &str,
) -> Result<Option<(String, String, qrp_dsl::Restriction)>, ScriptDiagnostic> {
    let mut out = Vec::new();
    let mut moved: Option<(String, qrp_dsl::Restriction)> = None;
    for line in script.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let clause_at = match words.as_slice() {
            ["import", "primary", _, "as", _, rest @ ..]
                if rest
                    .first()
                    .is_some_and(|w| matches!(*w, "markets" | "sectors" | "scales" | "price")) =>
            {
                Some(words.len() - rest.len())
            }
            _ => None,
        };
        let Some(at) = clause_at else {
            out.push(line.to_owned());
            continue;
        };
        if moved.is_some() {
            return Err(refuse(
                "STRATEGY_SCRIPT_MIGRATION",
                "`import primary` の行が2つあります",
                Span::new(0, 0),
            ));
        }
        let restriction = qrp_dsl::declared_restriction(line);
        let terms = universe_terms(restriction);
        if terms.is_empty() {
            // Every choice written out (the unrestricted import): the clause only goes away.
            moved = Some((String::new(), restriction));
            out.push(words[..at].join(" "));
            continue;
        }
        let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
        let call = format!("universe({})", terms.join(", "));
        out.push(format!("{indent}{}", words[..at].join(" ")));
        out.push(format!("{indent}{call}"));
        moved = Some((call, restriction));
    }
    let Some((universe, restriction)) = moved else {
        return Ok(None);
    };
    let mut written = out.join("\n");
    if script.ends_with('\n') {
        written.push('\n');
    }
    Ok(Some((written, universe, restriction)))
}

/// A script saved with a population clause (`markets`, `sectors`, `scales`, `price`) on its
/// `import primary` line, written with `universe(…)` instead (the clause is taken off the line
/// and a `universe(…)` line follows it). `None` for a script without a clause. The result is
/// lowered, and its population must be the old line's, or the script is refused.
/// (docs/spec/dsl.md §5)
pub fn move_clause_to_universe(script: &str) -> Result<Option<UniverseMove>, ScriptDiagnostic> {
    // A script of the FX market has nothing of the stock market's to rewrite.
    if crate::fx_script::is_fx(script) {
        return Ok(None);
    }
    let Some((written, universe, restriction)) = clause_to_universe(script)? else {
        return Ok(None);
    };
    let lowered = lower(&written)?;
    if qrp_dsl::declared_restriction(&lowered.declarations) != restriction {
        return Err(refuse(
            "STRATEGY_SCRIPT_MIGRATION",
            "書き直した母集団が元と違います",
            Span::new(0, 0),
        ));
    }
    Ok(Some(UniverseMove {
        script: written,
        universe,
        restriction,
    }))
}

// ---------------------------------------------------------------- the Exit split

/// What [`split_exit`] did to a script saved before the Exit was split in two.
#[derive(Clone, Debug, PartialEq)]
pub struct ExitSplit {
    /// The script written again.
    pub script: String,
    /// The terms that read the position, now in `exit_held(…)`.
    pub held: Vec<String>,
    /// The terms of the market that stay in `exit(…)` (they stop a buy now).
    pub market: Vec<String>,
    /// Whether the Exit had a Signal (`signal =`, `threshold =`; it stays in `exit(…)`).
    pub signal: bool,
    /// Whether the results of the version may change: an Exit that read the position never
    /// stopped a buy, but its market terms (and its Signal) that stay in `exit(…)` do.
    pub changes_results: bool,
    /// Whether a comment inside the old `exit(…)` was dropped by writing it again.
    pub comments_lost: bool,
}

/// The terms of an expression with each `|` split, and a term that is one pair of
/// parentheses opened (what the lowering put in parentheses and what was written apart come to
/// the same terms), blanks left out.
fn flat_terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for term in split_top(text, '|') {
        let chars: Vec<char> = term.chars().collect();
        let wrapped = chars.first() == Some(&'(') && {
            let mut depth = 0usize;
            let mut closes_at_end = false;
            for (i, c) in chars.iter().enumerate() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            closes_at_end = i + 1 == chars.len();
                            break;
                        }
                    }
                    _ => {}
                }
            }
            closes_at_end
        };
        if wrapped {
            out.extend(flat_terms(&term[1..term.len() - 1]));
        } else if !term.is_empty() {
            out.push(term.split_whitespace().collect());
        }
    }
    out
}

/// A script whose `exit(…)` reads the position, written as it is split in two: the terms
/// that read the position (a term is one `|` piece of an argument; a variable that reads it
/// counts) go to `exit_held(…)`, the others stay in `exit(…)`. `None` for a script that
/// lowers as it is. The result is lowered and compared to the old Exit term by term: nothing
/// else of the definition may differ, or the script is refused. (strategy.md §4.5)
pub fn split_exit(script: &str) -> Result<Option<ExitSplit>, ScriptDiagnostic> {
    // A script of the FX market has nothing of the stock market's to rewrite.
    if crate::fx_script::is_fx(script) {
        return Ok(None);
    }
    let strict = match lower(script) {
        Ok(_) => return Ok(None),
        Err(e) => e,
    };
    let old = lower_with(script, true).map_err(|_| strict.clone())?;
    let chars: Vec<char> = script.chars().collect();
    let (code, annotations) = strip_comments(&chars);
    let [site] = old
        .call_sites
        .iter()
        .filter(|s| s.call == Call::Exit)
        .collect::<Vec<_>>()[..]
    else {
        return Err(refuse(
            "STRATEGY_SCRIPT_MIGRATION",
            "`exit(…)` が1つではないので分けられません",
            Span::new(0, 0),
        ));
    };
    let reading: Vec<&str> = old
        .variables
        .iter()
        .filter(|v| v.reads_position)
        .map(|v| v.name.as_str())
        .collect();
    let reads = |term: &str| -> bool {
        let chars: Vec<char> = term.chars().collect();
        if reads_position(&chars) {
            return true;
        }
        let mut i = 0;
        while i < chars.len() {
            if is_ident_start(chars[i]) && (i == 0 || !is_ident_char(chars[i - 1])) {
                let end = (i..chars.len())
                    .find(|k| !is_ident_char(chars[*k]))
                    .unwrap_or(chars.len());
                let name: String = chars[i..end].iter().collect();
                // A name after a `.` is a field (`s.close`), not a variable.
                let field = chars[..i].iter().rev().find(|c| !c.is_whitespace()) == Some(&'.');
                if !field && reading.contains(&name.as_str()) {
                    return true;
                }
                i = end;
            } else {
                i += 1;
            }
        }
        false
    };
    let region: String = code[site.open + 1..site.close].iter().collect();
    let (mut market, mut held, mut named): (Vec<String>, Vec<String>, Vec<String>) =
        (Vec::new(), Vec::new(), Vec::new());
    for piece in split_top(&region, ',')
        .into_iter()
        .filter(|p| !p.is_empty())
    {
        let is_named = Call::Exit.named().iter().any(|name| {
            piece.strip_prefix(name).is_some_and(|rest| {
                let rest = rest.trim_start();
                rest.starts_with('=') && !rest.starts_with("==")
            })
        });
        if is_named {
            named.push(piece);
            continue;
        }
        let terms = split_top(&piece, '|');
        let sides: Vec<bool> = terms.iter().map(|t| reads(t)).collect();
        if sides.iter().all(|r| *r) {
            held.push(piece);
        } else if sides.iter().all(|r| !*r) {
            market.push(piece);
        } else {
            for (term, read) in terms.into_iter().zip(sides) {
                if read {
                    held.push(term);
                } else {
                    market.push(term);
                }
            }
        }
    }
    if held.is_empty() {
        return Err(strict);
    }
    let comments_in_exit = annotations
        .iter()
        .any(|a| a.span.start > site.open && a.span.start < site.close);
    let statement = site.span;
    let mut rewritten = String::new();
    let comments_lost;
    if market.is_empty() && named.is_empty() && !comments_in_exit {
        // The whole of it is read only while held: the call is renamed, as it was written.
        comments_lost = false;
        let name_end = statement.start + "exit".len();
        rewritten.extend(&chars[..statement.start]);
        rewritten.push_str("exit_held");
        rewritten.extend(&chars[name_end..]);
    } else {
        comments_lost = comments_in_exit;
        rewritten.extend(&chars[..statement.start]);
        let kept: Vec<&String> = market.iter().chain(&named).collect();
        if !kept.is_empty() {
            rewritten.push_str(&format!(
                "exit({})\n",
                kept.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        rewritten.push_str(&format!("exit_held({})", held.join(", ")));
        rewritten.extend(&chars[statement.end..]);
    }
    // What was written is what it was: only the Exit's terms moved.
    let new = lower(&rewritten)?;
    let (mut before, mut after) = (old.definition(), new.definition());
    let mut before_terms = flat_terms(&before.exit);
    let mut after_terms = flat_terms(&after.exit);
    after_terms.extend(flat_terms(after.exit_held.as_deref().unwrap_or_default()));
    before_terms.sort();
    after_terms.sort();
    (before.exit, after.exit) = (String::new(), String::new());
    (before.exit_held, after.exit_held) = (None, None);
    if before_terms != after_terms || before != after {
        return Err(refuse(
            "STRATEGY_SCRIPT_MIGRATION",
            "書き直したscriptが、Exitの項を移した以外で元と違います",
            Span::new(0, 0),
        ));
    }
    let signal = !named.is_empty();
    Ok(Some(ExitSplit {
        script: rewritten,
        changes_results: !market.is_empty() || signal,
        held,
        market,
        signal,
        comments_lost,
    }))
}

// ---------------------------------------------------------------- editing

fn replaced(chars: &[char], span: Span, with: &str) -> String {
    let mut out: String = chars[..span.start].iter().collect();
    out.push_str(with);
    out.extend(&chars[span.end..]);
    out
}

/// The script with the expression of the variable `name` replaced by `body` (the text
/// patches of a QQL query, `set`).
pub fn set_variable(script: &str, name: &str, body: &str) -> Result<String, ScriptDiagnostic> {
    let lowered = lower(script)?;
    let variable = lowered
        .variables
        .iter()
        .find(|v| v.name == name)
        .ok_or_else(|| {
            refuse(
                "STRATEGY_SCRIPT_VARIABLE",
                format!("変数 `{name}` はありません"),
                Span::new(0, 0),
            )
        })?;
    let chars: Vec<char> = script.chars().collect();
    Ok(replaced(&chars, variable.body, body.trim()))
}

/// The script with the condition `text` added as the last condition argument of `call` (a
/// line `call(text)` is appended when the script has none).
pub fn add_condition(script: &str, call: Call, text: &str) -> Result<String, ScriptDiagnostic> {
    let lowered = lower(script)?;
    let text = text.trim();
    let chars: Vec<char> = script.chars().collect();
    let Some(site) = lowered.call_sites.iter().find(|s| s.call == call) else {
        let mut out = script.trim_end().to_owned();
        out.push_str(&format!("\n{}({text})\n", call.name()));
        return Ok(out);
    };
    let last = lowered
        .arguments
        .iter()
        .filter(|a| a.call == call)
        .map(|a| a.span)
        .max_by_key(|s| s.end);
    Ok(match last {
        Some(last) => replaced(&chars, Span::new(last.end, last.end), &format!(", {text}")),
        None => {
            let named = (site.open + 1..site.close).any(|k| !chars[k].is_whitespace());
            let at = Span::new(site.open + 1, site.open + 1);
            replaced(
                &chars,
                at,
                &if named {
                    format!("{text}, ")
                } else {
                    text.to_owned()
                },
            )
        }
    })
}

/// The script without the condition argument of `call` that is the variable `key` or reads
/// `key` (ignoring blanks).
pub fn drop_condition(script: &str, call: Call, key: &str) -> Result<String, ScriptDiagnostic> {
    let lowered = lower(script)?;
    let chars: Vec<char> = script.chars().collect();
    let squeeze = |text: &str| text.split_whitespace().collect::<String>();
    let wanted = squeeze(key);
    let own: Vec<&Argument> = lowered
        .arguments
        .iter()
        .filter(|a| a.call == call)
        .collect();
    let found = own.iter().position(|a| {
        a.name.as_deref() == Some(key.trim())
            || squeeze(&chars[a.span.start..a.span.end].iter().collect::<String>()) == wanted
    });
    let Some(k) = found else {
        return Err(refuse(
            "STRATEGY_SCRIPT_ARGUMENT",
            format!(
                "`{}(…)` に `{}` という引数はありません",
                call.name(),
                key.trim()
            ),
            Span::new(0, 0),
        ));
    };
    // Only the argument itself goes, with one comma next to it (the one after it, or, for the
    // last argument, the one before it): the named arguments (`score =`, `threshold =`) and the
    // other conditions around it stay where they are.
    let span = own[k].span;
    // Blanks and comments between the argument and its neighbour comma are skipped (a comment
    // after the argument, on the line of a multi-line call, is not the comma).
    let skippable = |i: usize| {
        chars[i].is_whitespace()
            || lowered
                .annotations
                .iter()
                .any(|a| a.span.start <= i && i < a.span.end)
    };
    let mut end = span.end;
    while end < chars.len() && skippable(end) {
        end += 1;
    }
    let cut = if chars.get(end) == Some(&',') {
        end += 1;
        while end < chars.len() && chars[end].is_whitespace() {
            end += 1;
        }
        Span::new(span.start, end)
    } else {
        let mut start = span.start;
        while start > 0 && skippable(start - 1) {
            start -= 1;
        }
        if start > 0 && chars[start - 1] == ',' {
            Span::new(start - 1, span.end)
        } else {
            span
        }
    };
    Ok(replaced(&chars, cut, ""))
}
