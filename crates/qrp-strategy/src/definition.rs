//! The Strategy definition: shared declarations (with the snapshots), Filter / Entry / Exit
//! / exit1 expressions and the entry threshold, compiled into one checked program per role
//! (strategy.md §2.1, §4.1).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use qrp_dsl::expand::{self, Call, Expanded, FeatureLookup};
use qrp_dsl::{
    Base, BinaryOp, Diagnostic, Function, Kind, Literal, Mode, NodeId, NodeKind, POSITION,
    ParamKind, ParamValue, PositionTypes, Program, Scope, Span, Type, UnaryOp, Unit,
};

use crate::area::reason_of;
use crate::position::Layer;
use qrp_dsl::Cell;
use qrp_engine::{Allocation, PositionContext};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
    Filter,
    Entry,
    Exit,
    /// The first stage of a two-stage Exit.
    Exit1,
    /// The Exit that is read only while the instrument is held: it may read `position` and
    /// never stops a buy (strategy.md §4.5).
    ExitHeld,
    /// The Condition of the stage after the Entry and before the ranking and the slots
    /// (strategy.md §4.3): a candidate it does not hold for is not bought.
    Selection,
    /// The score that sells at its threshold (strategy.md §4.5), read into the Exit.
    ExitSignal,
}

impl Role {
    pub fn code(self) -> &'static str {
        match self {
            Role::Filter => "filter",
            Role::Entry => "entry",
            Role::Exit => "exit",
            Role::Exit1 => "exit1",
            Role::ExitHeld => "exit_held",
            Role::Selection => "selection",
            Role::ExitSignal => "exit_signal",
        }
    }
}

/// `entry_threshold`: a number in 0..1 or a reference `$name` to a `Number` parameter.
/// In JSON it is the number, or the string `"$name"`.
#[derive(Clone, PartialEq, Debug)]
pub enum Threshold {
    Value(f64),
    Parameter(String),
}

impl Serialize for Threshold {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Threshold::Value(v) => serializer.serialize_f64(*v),
            Threshold::Parameter(name) => serializer.serialize_str(&format!("${name}")),
        }
    }
}

impl<'de> Deserialize<'de> for Threshold {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Number(n) => n
                .as_f64()
                .map(Threshold::Value)
                .ok_or_else(|| serde::de::Error::custom("entry_threshold is not a number")),
            serde_json::Value::String(text) => Threshold::parse_reference(&text)
                .ok_or_else(|| serde::de::Error::custom("entry_threshold is not `$name`")),
            _ => Err(serde::de::Error::custom(
                "entry_threshold is a number or `$name`",
            )),
        }
    }
}

impl Threshold {
    /// `$name` with an identifier name.
    pub fn parse_reference(text: &str) -> Option<Threshold> {
        let name = text.strip_prefix('$')?;
        let mut chars = name.chars();
        let first = chars.next()?;
        ((first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| Threshold::Parameter(name.to_owned()))
    }
}

/// A Strategy as the editor holds it. `declarations` are the shared `$parameter`,
/// `import` and `snapshot <name> = <expression>` lines.
#[derive(Clone, PartialEq, Debug)]
pub struct Definition {
    pub declarations: String,
    pub filter: Option<String>,
    pub entry: String,
    /// The Condition a candidate must also hold, after the Entry and before the ranking and
    /// the slots (strategy.md §4.3); `None` for none. Backtest, Paper and Live only: the
    /// instrument screen follows each instrument alone and does not apply it.
    pub selection: Option<String>,
    /// The Exit of the market: it reads no `position` and holds for an instrument not held as
    /// for one held, so it also stops a buy (strategy.md §4.3). May be empty with an
    /// `exit_held` or an Exit Signal.
    pub exit: String,
    /// The Exit read only while held (it may read `position`; it never stops a buy), alone or
    /// with `exit` (strategy.md §4.5); `None` for none.
    pub exit_held: Option<String>,
    /// The first stage of a two-stage Exit (strategy.md §4.5); `None` for a one-stage Exit.
    pub exit1: Option<String>,
    /// A score that sells at or above `exit_threshold`, whatever the Exit says; `None` for
    /// none (strategy.md §4.5).
    pub exit_signal: Option<String>,
    pub exit_threshold: Option<f64>,
    pub entry_threshold: Threshold,
    /// The share of the lots of the first BUY exit1 sells, in (0, 1), only with an `exit1`;
    /// `None` is a half (strategy.md §4.5). The lots are rounded down; a share under one lot
    /// sells nothing.
    pub exit1_ratio: Option<f64>,
    /// The same for the later stages (`exit2` to `exit4` of a script), in order: one entry per
    /// stage after the first, `None` a half. A script's later stages are in `exit1` itself, each
    /// guarded by `position.stage` (the stages sold), so the `exit1` is the condition of the
    /// stage next to sell; this says how much each sells. Empty for a one-stage Exit.
    pub exit_more_ratios: Vec<Option<f64>>,
    /// The parameters (by name) that only a script's `chart(…)` reads: they are used, though no
    /// role's expression reads them (a chart's expressions are not part of a definition), so
    /// they are not "unused" ([`DSL_UNUSED_PARAMETER`](Strategy::check)). They change nothing a
    /// run reads: [`Strategy::parameters_unread`] lists them. Empty for a definition
    /// written by hand and for a script whose charts read no parameter nobody else reads.
    pub chart_reads: Vec<String>,
}

/// The threshold of a definition without a Signal (strategy.md §4.1): every score is 1.
pub const OMITTED_SIGNAL_THRESHOLD: f64 = 1.0;

/// The Entry that holds on every day with a price, for a definition without a Signal.
pub(crate) fn constant_entry(declarations: &str) -> String {
    let alias = declarations
        .lines()
        .filter_map(|line| line.trim().strip_prefix("import primary "))
        .find_map(|rest| {
            // `... as s` or `... as s markets 111,112`: the alias is the word after `as`.
            rest.split_once(" as ")
                .and_then(|(_, after)| after.split_whitespace().next())
        })
        .unwrap_or("s");
    format!("digital_score({alias}.close, 0, 1e9)")
}

impl Definition {
    /// The stage part of the definition's allocation (what each stage sells, and how many
    /// stages there are), for a run that gives its own [`Allocation`] in place of the
    /// Strategy's.
    pub fn stage_allocation(&self) -> Allocation {
        allocation(self).unwrap_or_else(|_| Allocation {
            exit1_ratio: self.exit1_ratio,
            ..Allocation::default()
        })
    }

    /// The market divisions the declarations' primary import restricts the population to.
    pub fn restriction(&self) -> qrp_dsl::Restriction {
        qrp_dsl::declared_restriction(&self.declarations)
    }

    /// The program of `expression` under this definition's shared declarations (its `import`s
    /// and `$parameter`s; the `snapshot` and `track` lines are left out), with the calls of
    /// saved Features in it expanded, and the calls expanded (the version each resolved to).
    /// For an expression a QQL query asks to evaluate beside the definition's own roles.
    pub fn compile_expression(
        &self,
        expression: &str,
        parameters: &[(&str, ParamValue)],
        lookup: &dyn FeatureLookup,
    ) -> Result<(Program, Vec<expand::Call>), Vec<Diagnostic>> {
        let (without_tracks, _) = split_lines(self.declarations.trim_end(), qrp_dsl::TRACK);
        let (declarations, _) = split_lines(&without_tracks, qrp_dsl::SNAPSHOT);
        expand::compile_shared(
            &format!("{declarations}\n{expression}"),
            Mode::Strategy,
            parameters,
            lookup,
        )
        .map(|compiled| (compiled.program, compiled.expanded.calls))
    }

    /// Whether the Signal is left empty: the Condition alone decides, all candidates tied.
    pub fn omits_signal(&self) -> bool {
        self.entry.trim().is_empty()
    }

    /// The Exit Signal, when it is written.
    fn written_exit_signal(&self) -> Option<&str> {
        self.exit_signal.as_deref().filter(|s| !s.trim().is_empty())
    }

    /// The expression the Entry evaluates.
    fn entry_source(&self) -> String {
        if self.omits_signal() {
            constant_entry(&self.declarations)
        } else {
            self.entry.clone()
        }
    }
}

/// A definition whose roles have their calls of saved Features expanded
/// (docs/spec/dsl.md §9), with what is needed to put a span of an expanded role back to the
/// text as written.
pub struct Expansion {
    pub definition: Definition,
    roles: Vec<ExpandedRole>,
    /// The expressions of `snapshot` and `track` lines that were rewritten, in order.
    lines: Vec<ExpandedLine>,
}

/// The part of a `snapshot` or `track` line that held Feature calls: where it was written and
/// where its expansion lies in the expanded declarations (both in characters).
struct ExpandedLine {
    old: Span,
    new: Span,
    /// The calls expanded in it: where each lies in the expanded declarations, where it was
    /// written, and its `name@version`.
    calls: Vec<ExpandedCall>,
}

struct ExpandedCall {
    new: Span,
    written: Span,
    label: String,
}

/// The calls of an expanded part: their spans in its text, as written in `full`, and labels.
type PartCalls = Vec<(Span, Span, String)>;

/// One expansion of a `snapshot` or `track` line: the span of `full` it replaces, the
/// replacement, and its calls (their spans in the replacement, and as written in `full`).
struct LineExpansion {
    old: Span,
    text: String,
    calls: PartCalls,
}

/// The text of a part of a line with its newlines read as spaces (a saved Feature may be
/// written over several lines; the declarations are read line by line), one for one so that
/// spans keep their place.
fn on_one_line(text: &str) -> String {
    text.chars()
        .map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c })
        .collect()
}

struct ExpandedRole {
    role: Role,
    expanded: Expanded,
    /// Characters of `declarations + "\n"` before the role's expression.
    offset: usize,
}

impl Definition {
    /// The definition with the Feature calls of its roles and of its `snapshot` and `track`
    /// lines expanded (the other declarations do not call Features). Everything that checks or
    /// runs a definition does so on the expanded one; `Expansion::locate` and
    /// `Expansion::written_span` put diagnostics and outlines back to the text as written (a
    /// diagnostic inside a call of a `snapshot` or `track` line points at the line's expression).
    pub fn expand(&self, lookup: &dyn FeatureLookup) -> Result<Expansion, Vec<RoleDiagnostic>> {
        let full = self.declarations.trim_end();
        let (without_tracks, _) = split_lines(full, qrp_dsl::TRACK);
        let (declarations, _) = split_lines(&without_tracks, qrp_dsl::SNAPSHOT);
        let offset = declarations.chars().count() + 1;
        let mut definition = self.clone();
        let mut roles = Vec::new();
        let mut diagnostics = Vec::new();
        // The snapshots that calls of parts brought (docs/spec/strategy.md 部品): declared once
        // at the end of the declarations.
        let mut hoisted: Vec<expand::Hoisted> = Vec::new();
        let mut one = |role: Role, text: &str| -> Option<String> {
            if text.trim().is_empty() {
                return None;
            }
            match expand::expand(&format!("{declarations}\n{text}"), Mode::Strategy, lookup) {
                Ok(expanded) if expanded.is_expanded() => {
                    for h in &expanded.hoisted {
                        match hoisted.iter().find(|known| known.name == h.name) {
                            None => hoisted.push(h.clone()),
                            Some(known) if known.expression == h.expression => {}
                            Some(_) => diagnostics.push(RoleDiagnostic {
                                role: Some(role),
                                diagnostic: Diagnostic::new(
                                    "STRATEGY_SNAPSHOT_DECLARATION",
                                    format!(
                                        "部品が持ち込む snapshot `{}` が、違う式で2回宣言されます",
                                        h.name
                                    ),
                                    Span::new(0, 0),
                                ),
                            }),
                        }
                    }
                    let text: String = expanded.text.chars().skip(offset).collect();
                    roles.push(ExpandedRole {
                        role,
                        expanded,
                        offset,
                    });
                    Some(text)
                }
                Ok(_) => None,
                Err(found) => {
                    diagnostics.extend(found.into_iter().map(|d| locate(role, d, offset)));
                    None
                }
            }
        };
        if let Some(text) = definition
            .filter
            .clone()
            .and_then(|t| one(Role::Filter, &t))
        {
            definition.filter = Some(text);
        }
        if let Some(text) = one(Role::Entry, &self.entry) {
            definition.entry = text;
        }
        if let Some(text) = definition
            .selection
            .clone()
            .and_then(|t| one(Role::Selection, &t))
        {
            definition.selection = Some(text);
        }
        if let Some(text) = one(Role::Exit, &self.exit) {
            definition.exit = text;
        }
        if let Some(text) = definition
            .exit_held
            .clone()
            .and_then(|t| one(Role::ExitHeld, &t))
        {
            definition.exit_held = Some(text);
        }
        if let Some(text) = definition.exit1.clone().and_then(|t| one(Role::Exit1, &t)) {
            definition.exit1 = Some(text);
        }
        if let Some(text) = definition
            .exit_signal
            .clone()
            .and_then(|t| one(Role::ExitSignal, &t))
        {
            definition.exit_signal = Some(text);
        }
        let lines = match self.expand_lines(full, &without_tracks, &declarations, lookup) {
            Ok(lines) => lines,
            Err(found) => {
                diagnostics.extend(found);
                Vec::new()
            }
        };
        if !diagnostics.is_empty() {
            return Err(diagnostics);
        }
        let mut written = Vec::new();
        if !lines.is_empty() {
            let mut text: Vec<char> = full.chars().collect();
            let mut delta = 0isize;
            for line in lines.iter().rev() {
                text.splice(line.old.start..line.old.end, line.text.chars());
            }
            for line in lines {
                let start = (line.old.start as isize + delta) as usize;
                let length = line.text.chars().count();
                delta += length as isize - (line.old.end - line.old.start) as isize;
                written.push(ExpandedLine {
                    old: line.old,
                    new: Span::new(start, start + length),
                    calls: line
                        .calls
                        .into_iter()
                        .map(|(now, written, label)| ExpandedCall {
                            new: Span::new(start + now.start, start + now.end),
                            written,
                            label,
                        })
                        .collect(),
                });
            }
            let rest = &self.declarations[full.len()..];
            definition.declarations = text.into_iter().collect::<String>() + rest;
        }
        if !hoisted.is_empty() {
            let mut text = definition.declarations.trim_end().to_owned();
            for h in &hoisted {
                text.push_str(&format!(
                    "\nsnapshot {} = {}",
                    h.name,
                    on_one_line(&h.expression)
                ));
            }
            text.push('\n');
            definition.declarations = text;
        }
        Ok(Expansion {
            definition,
            roles,
            lines: written,
        })
    }

    /// The `snapshot` and `track` expressions of `full` that call Features, in order of
    /// position.
    fn expand_lines(
        &self,
        full: &str,
        without_tracks: &str,
        declarations: &str,
        lookup: &dyn FeatureLookup,
    ) -> Result<Vec<LineExpansion>, Vec<RoleDiagnostic>> {
        let offset = declarations.chars().count() + 1;
        let mut found = Vec::new();
        let mut replaced = Vec::new();
        // `text` has the length of the line's expression (what is not the part to expand is
        // spaces), so that a span in it is a span of the expression. The result is the
        // expanded text (newlines as spaces) and its calls: their spans in that text and as
        // written in `full`, with their labels.
        let mut part = |line: &SnapshotLine, text: &str| -> Option<(String, PartCalls)> {
            match expand::expand(&format!("{declarations}\n{text}"), Mode::Strategy, lookup) {
                Ok(expanded) if expanded.is_expanded() => {
                    let calls = expanded
                        .regions()
                        .map(|(written, now, label)| {
                            (
                                Span::new(now.start - offset, now.end - offset),
                                Span::new(
                                    written.start - offset + line.expression,
                                    written.end - offset + line.expression,
                                ),
                                label.to_owned(),
                            )
                        })
                        .collect();
                    let text: String = expanded.text.chars().skip(offset).collect();
                    Some((on_one_line(&text), calls))
                }
                Ok(_) => None,
                Err(errors) => {
                    for mut d in errors {
                        if d.span.start >= offset {
                            d.span = Span::new(
                                d.span.start - offset + line.expression,
                                d.span.end - offset + line.expression,
                            );
                        }
                        found.push(declared(d));
                    }
                    None
                }
            }
        };
        let tracks = split_lines(full, qrp_dsl::TRACK).1;
        let snapshots = split_lines(without_tracks, qrp_dsl::SNAPSHOT).1;
        for line in &snapshots {
            if line.name.is_some()
                && let Some((text, calls)) = part(line, &line.text)
            {
                replaced.push(LineExpansion {
                    old: Span::new(line.expression, line.span.end),
                    text,
                    calls,
                });
            }
        }
        for line in &tracks {
            if line.name.is_none() {
                continue;
            }
            let Some((max, value, when)) = unwrap_track(&line.text) else {
                continue;
            };
            let new_value = part(line, &value);
            let new_when = when.as_deref().and_then(|w| part(line, w));
            if new_value.is_none() && new_when.is_none() {
                continue;
            }
            // ` max(<value>)` then ` when <condition>`; a call's place in the part is moved
            // to its place in the line by what the part lacks in front (its blanks) and has
            // before it (the new text in front).
            let mut calls = Vec::new();
            let place = |calls: &mut PartCalls, text: &str, found: PartCalls, before: usize| {
                let lead = text.chars().take_while(|c| c.is_whitespace()).count();
                for (now, written, label) in found {
                    let now = Span::new(
                        now.start.saturating_sub(lead) + before,
                        now.end.saturating_sub(lead) + before,
                    );
                    calls.push((now, written, label));
                }
            };
            let (value, value_calls) = match new_value {
                Some(found) => found,
                None => (value, Vec::new()),
            };
            let opening = format!(" {}(", if max { "max" } else { "min" });
            let mut text = format!("{opening}{})", value.trim());
            place(&mut calls, &value, value_calls, opening.chars().count());
            let (when, when_calls) = match new_when {
                Some((text, found)) => (Some(text), found),
                None => (when, Vec::new()),
            };
            if let Some(when) = when {
                let joiner = format!(" {} ", qrp_dsl::WHEN);
                let before = text.chars().count() + joiner.chars().count();
                text.push_str(&joiner);
                text.push_str(when.trim());
                place(&mut calls, &when, when_calls, before);
            }
            replaced.push(LineExpansion {
                old: Span::new(line.expression, line.span.end),
                text,
                calls,
            });
        }
        if !found.is_empty() {
            return Err(found);
        }
        replaced.sort_by_key(|l| l.old.start);
        Ok(replaced)
    }
}

impl Expansion {
    /// Whether any role had a call.
    pub fn is_expanded(&self) -> bool {
        !self.roles.is_empty() || !self.lines.is_empty()
    }

    /// A span of the expanded declarations as a span of the declarations as written: a span
    /// inside an expanded `snapshot` or `track` expression is the whole expression as written.
    fn written_declared(&self, span: Span) -> Span {
        let map = |at: usize, end: bool| {
            let mut shift = 0isize;
            for line in &self.lines {
                if at >= line.new.end {
                    shift +=
                        line.old.end as isize - line.old.start as isize - line.new.end as isize
                            + line.new.start as isize;
                } else if at >= line.new.start {
                    return if end { line.old.end } else { line.old.start };
                } else {
                    break;
                }
            }
            (at as isize + shift) as usize
        };
        Span::new(map(span.start, false), map(span.end, true))
    }

    /// A diagnostic of the checker on the expanded definition as one of the text as written.
    pub fn locate(&self, mut found: RoleDiagnostic) -> RoleDiagnostic {
        let Some(role) = found.role else {
            let span = found.diagnostic.span;
            // Inside an expanded call: said by the call, at the call as written.
            let call = self
                .lines
                .iter()
                .flat_map(|l| &l.calls)
                .find(|c| c.new.start <= span.start && span.start < c.new.end);
            match call {
                Some(call) => {
                    found.diagnostic.message =
                        format!("`{}` の中: {}", call.label, found.diagnostic.message);
                    found.diagnostic.span = call.written;
                }
                None => found.diagnostic.span = self.written_declared(span),
            }
            return found;
        };
        let Some(own) = self.roles.iter().find(|r| r.role == role) else {
            return found;
        };
        let span = found.diagnostic.span;
        found.diagnostic.span = Span::new(span.start + own.offset, span.end + own.offset);
        let mut located = own.expanded.locate(found.diagnostic);
        located.span = Span::new(
            located.span.start.saturating_sub(own.offset),
            located.span.end.saturating_sub(own.offset),
        );
        found.diagnostic = located;
        found
    }

    /// A span within the expanded text of `role` as a span within the text as written.
    pub fn written_span(&self, role: Role, span: Span) -> Span {
        let Some(own) = self.roles.iter().find(|r| r.role == role) else {
            return span;
        };
        let mapped = own
            .expanded
            .written_span(Span::new(span.start + own.offset, span.end + own.offset));
        Span::new(
            mapped.start.saturating_sub(own.offset),
            mapped.end.saturating_sub(own.offset),
        )
    }

    /// The calls of each role, their spans within the role's text as written.
    pub fn calls(&self) -> Vec<(Role, Call)> {
        self.roles
            .iter()
            .flat_map(|r| {
                r.expanded.calls.iter().map(move |call| {
                    let mut call = call.clone();
                    call.span = Span::new(
                        call.span.start.saturating_sub(r.offset),
                        call.span.end.saturating_sub(r.offset),
                    );
                    (r.role, call)
                })
            })
            .collect()
    }
}

/// A diagnostic of one role's expression (span within that expression), or of the shared
/// declarations / threshold (`role: None`, span within `declarations`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RoleDiagnostic {
    pub role: Option<Role>,
    pub diagnostic: Diagnostic,
}

/// `snapshot <name> = <expression>` of the shared declarations: a market value taken at the
/// decision of a position's first BUY and kept while the position is held
/// (`position.snap.<name>` in the Exit and exit1).
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub name: String,
    pub program: Program,
    /// The value is a price per share (`Price<JPY>`), which a share conversion restates.
    pub per_share: bool,
}

/// `track <name> = max(<expression>) [when <condition>]` (or `min`) of the shared
/// declarations: a value of the held position that its day's `expression` raises (lowers)
/// and never takes back, kept while the position is held (`position.track.<name>` in the
/// Exit and exit1). The expression and the condition may read the market and the position
/// (not the tracks); a day on which the condition is not true, or the expression is
/// unknown, leaves the track as it was.
#[derive(Clone, Debug)]
pub struct Track {
    pub name: String,
    /// `max(...)`; otherwise `min(...)`.
    pub max: bool,
    /// The value is a price per share (`Price<JPY>`), which a share conversion restates.
    pub per_share: bool,
    pub(crate) value: Layer,
    pub(crate) when: Option<Layer>,
}

impl Track {
    /// The market subexpressions the track reads over the period: the expression's, then
    /// the condition's.
    pub fn markets(&self) -> impl Iterator<Item = &Program> {
        self.value
            .markets
            .iter()
            .chain(self.when.iter().flat_map(|w| w.markets.iter()))
    }

    /// The number of [`Track::markets`].
    pub fn market_count(&self) -> usize {
        self.value.markets.len() + self.when.as_ref().map_or(0, |w| w.markets.len())
    }

    /// The expression's cell for the held position today (`market(k)`: the cell of
    /// [`Track::markets`] `k`), or `None` when the condition is not true: the track is
    /// then not updated. `stack` is working space.
    pub fn step(
        &self,
        market: &dyn Fn(usize) -> Cell,
        position: &PositionContext<'_>,
        stack: &mut Vec<Cell>,
    ) -> Option<Cell> {
        let snapshot = |code: u8| reason_of(code);
        if let Some(when) = &self.when {
            let n = self.value.markets.len();
            match when.value(&|m| market(n + m), position, &snapshot, stack) {
                Ok(v) if v != 0.0 => {}
                _ => return None,
            }
        }
        Some(self.value.value(market, position, &snapshot, stack))
    }
}

/// One series of a Strategy evaluated over the period into the Preview's area: a role, a
/// market subexpression of a role that reads the held position, a snapshot or a market
/// subexpression of a track. `stem` names
/// its files (`<stem>.values`, `<stem>.reasons`).
#[derive(Clone, Copy, Debug)]
pub struct Column<'a> {
    pub stem: &'a str,
    pub program: &'a Program,
    /// Whether the output is masked outside the universe (`OUTSIDE_PRIMARY_MEMBERSHIP`):
    /// Filter and Entry, not the Exit side (strategy.md §4.3).
    pub admission: bool,
}

/// A definition checked under one binding of its parameters.
#[derive(Clone, Debug)]
pub struct Strategy {
    pub filter: Option<Program>,
    pub entry: Program,
    pub selection: Option<Program>,
    /// The Exit a held instrument is decided by: `exit` and `exit_held` together (a `|`).
    pub exit: Program,
    /// The Exit of the market alone (`exit` and the Exit Signal, no `position`) when an
    /// `exit_held` is also written: what an instrument not held is decided by, as a column of
    /// its own (the Exit file when `exit_held` makes `exit` a layer). `None` when `exit` is
    /// the whole Exit, or when only an `exit_held` is written (then no Exit stops a buy).
    pub buy_exit: Option<Program>,
    /// The `exit_held` alone.
    pub exit_held: Option<Program>,
    pub exit1: Option<Program>,
    /// The Exit Signal alone, and its threshold; `exit` already holds them.
    pub exit_signal: Option<Program>,
    pub exit_threshold: Option<f64>,
    pub snapshots: Vec<Snapshot>,
    pub tracks: Vec<Track>,
    pub entry_threshold: f64,
    pub allocation: Allocation,
    /// The Exit when it reads the held position, and the exit1 (always), split for the day
    /// loop.
    pub(crate) exit_layer: Option<Layer>,
    pub(crate) exit1_layer: Option<Layer>,
    /// The column stems, in [`Strategy::columns`] order.
    stems: Vec<String>,
    /// [`Definition::chart_reads`].
    chart_reads: Vec<String>,
}

impl Strategy {
    /// The market divisions the Strategy's primary import is restricted to (every role
    /// shares the declarations; [`Restriction::ALL`] without the clauses).
    pub fn restriction(&self) -> qrp_dsl::Restriction {
        self.entry.restriction()
    }

    /// The identity of the dynamic population of the Strategy's `universe(…)` (every role
    /// carries the same one); `None` without one.
    pub fn population_digest(&self) -> Option<String> {
        self.entry.population_digest()
    }

    pub fn program(&self, role: Role) -> Option<&Program> {
        match role {
            Role::Filter => self.filter.as_ref(),
            Role::Entry => Some(&self.entry),
            Role::Selection => self.selection.as_ref(),
            Role::Exit => Some(&self.exit),
            Role::ExitHeld => self.exit_held.as_ref(),
            Role::Exit1 => self.exit1.as_ref(),
            Role::ExitSignal => self.exit_signal.as_ref(),
        }
    }

    /// The lines of the price levels the roles compare against, at most `limit` (Entry, Filter,
    /// Exit, exit1, each as written; a line two roles share counts once), and how many more there are.
    pub fn price_levels(&self, limit: usize) -> (Vec<qrp_dsl::PriceLevel>, usize) {
        let mut seen = std::collections::HashSet::new();
        let found: Vec<qrp_dsl::PriceLevel> = [Role::Entry, Role::Filter, Role::Exit, Role::Exit1]
            .into_iter()
            .filter_map(|role| self.program(role))
            .flat_map(Program::price_levels)
            .filter(|level| seen.insert(level.program.expression_text().to_owned()))
            .collect();
        let more = found.len().saturating_sub(limit);
        (found.into_iter().take(limit).collect(), more)
    }

    /// Whether the decisions read the held position: an Exit or exit1 with `position.*`,
    /// an exit1 or a snapshot.
    pub fn reads_position(&self) -> bool {
        self.exit_layer.is_some()
            || self.exit1_layer.is_some()
            || !self.snapshots.is_empty()
            || !self.tracks.is_empty()
    }

    /// Whether an `exit_held` is written: the Exit is then decided in the day loop for the
    /// held instruments (`exit` and `exit_held` together), and the Exit file holds `exit`
    /// alone (a known false where only an `exit_held` is written).
    pub fn exit_reads_position(&self) -> bool {
        self.exit_layer.is_some()
    }

    /// The series a Preview evaluates over the period: the Filter, the Entry, the Exit
    /// (`exit.m<k>`, its market subexpressions, when an `exit_held` is written), the
    /// exit1's market subexpressions (`exit1.m<k>`), the snapshots (`snap.<k>`) and the tracks'
    /// market subexpressions, then the Exit of the market (`exit`) when an `exit_held` makes the
    /// Exit a layer.
    pub fn columns(&self) -> Vec<Column<'_>> {
        let mut programs: Vec<(&Program, bool)> = Vec::new();
        if let Some(filter) = &self.filter {
            programs.push((filter, true));
        }
        programs.push((&self.entry, true));
        if let Some(selection) = &self.selection {
            programs.push((selection, true));
        }
        match &self.exit_layer {
            None => programs.push((&self.exit, false)),
            Some(layer) => programs.extend(layer.markets.iter().map(|p| (p, false))),
        }
        if let Some(layer) = &self.exit1_layer {
            programs.extend(layer.markets.iter().map(|p| (p, false)));
        }
        programs.extend(self.snapshots.iter().map(|s| (&s.program, false)));
        for track in &self.tracks {
            programs.extend(track.markets().map(|p| (p, false)));
        }
        // Last, so that no other column moves: the Exit of the market, the Exit file read for
        // an instrument not held.
        if let Some(buy) = &self.buy_exit {
            programs.push((buy, false));
        }
        programs
            .into_iter()
            .zip(&self.stems)
            .map(|((program, admission), stem)| Column {
                stem,
                program,
                admission,
            })
            .collect()
    }

    /// `Ok` when `other` has the structure of this Strategy: the same columns (so the same
    /// role files), snapshots, tracks, number of Exit and exit1 terms,
    /// allocation and market restriction. The entry threshold may differ: each day is decided
    /// by the threshold of its version. Two such versions differ only in their programs,
    /// so a Preview can take the roles of a day from either and carry a held position (its
    /// snapshots, tracks and the engine's state) across the switch. Otherwise the first
    /// difference, in words.
    pub fn same_structure(&self, other: &Strategy) -> Result<(), String> {
        let terms = |layer: &Option<Layer>| layer.as_ref().map(|l| l.term_texts_ref().count());
        if self.stems != other.stems {
            return Err(
                "使う役割の列(Filter・Selection・Exit・exit1・snapshot・trackの有無と数)が違います"
                    .into(),
            );
        }
        let names = |s: &Strategy| -> Vec<(String, bool)> {
            s.snapshots
                .iter()
                .map(|x| (x.name.clone(), x.per_share))
                .collect()
        };
        if names(self) != names(other) {
            return Err("snapshotの名前または価格かどうかが違います".into());
        }
        let tracks = |s: &Strategy| -> Vec<(String, bool, bool)> {
            s.tracks
                .iter()
                .map(|x| (x.name.clone(), x.max, x.per_share))
                .collect()
        };
        if tracks(self) != tracks(other) {
            return Err("trackの名前・max/min・価格かどうかが違います".into());
        }
        if terms(&self.exit_layer) != terms(&other.exit_layer)
            || terms(&self.exit1_layer) != terms(&other.exit1_layer)
        {
            return Err("Exit・exit1の項の数が違います".into());
        }
        if self.allocation != other.allocation {
            return Err("配分(保有数の上限など)が違います".into());
        }
        if self.restriction() != other.restriction() {
            return Err("市場の限定が違います".into());
        }
        Ok(())
    }

    /// The parameter names declared by the shared declarations, in declaration order.
    pub fn parameter_names(&self) -> Vec<&str> {
        self.entry
            .parameters()
            .iter()
            .map(|p| p.name.as_str())
            .collect()
    }

    /// The parameters some role compares with `==` or `!=` (`$mode == 2`): a number that
    /// picks one of several ways, where a threshold or a count of days is compared with
    /// `<` or `>` or handed to a function.
    pub fn parameters_compared_equal(&self) -> BTreeSet<&str> {
        let mut found = BTreeSet::new();
        for program in self.written_programs() {
            let nodes = &program.source().ast.nodes;
            for node in nodes {
                if let NodeKind::Binary(BinaryOp::Eq | BinaryOp::Ne, a, b) = &node.kind {
                    for side in [a, b] {
                        if let NodeKind::Param(name) = &nodes[*side].kind {
                            found.insert(name.as_str());
                        }
                    }
                }
            }
        }
        found
    }

    /// The programs of what the definition writes: the roles', the snapshots' and the market
    /// parts of the tracks', each with the programs of its population.
    fn written_programs(&self) -> impl Iterator<Item = &Program> {
        let roles = [
            self.filter.as_ref(),
            Some(&self.entry),
            self.selection.as_ref(),
            Some(&self.exit),
            self.buy_exit.as_ref(),
            self.exit_held.as_ref(),
            self.exit1.as_ref(),
            self.exit_signal.as_ref(),
        ];
        roles
            .into_iter()
            .flatten()
            .chain(self.snapshots.iter().map(|snapshot| &snapshot.program))
            .chain(self.tracks.iter().flat_map(Track::markets))
            .flat_map(|p| std::iter::once(p).chain(p.population_programs()))
    }

    /// The parameters written in some expression that none reads under the values bound:
    /// each stands only behind a side of `&` whose other side is false by the literals and
    /// the parameters alone, or of `|` whose other side is true (`!$avoid | x < $vol_max`
    /// with `$avoid` false: `&` and `|` are decided by the known side, dsl.md §4). Another
    /// value of the parameter gives the same results while the switch stays as it is. The
    /// parameters only a `chart(…)` reads ([`Definition::chart_reads`]) are among them: no
    /// run reads them, so none of their values changes a result, and a value sweep does not
    /// take them for an axis.
    pub fn parameters_unread(&self) -> BTreeSet<&str> {
        let (mut written, mut read) = (BTreeSet::new(), BTreeSet::new());
        for program in self.written_programs() {
            let ast = &program.source().ast;
            for node in &ast.nodes {
                if let NodeKind::Param(name) = &node.kind {
                    written.insert(name.as_str());
                }
            }
            // What each condition is by the literals and the parameters alone, where that
            // decides it (children precede their parent): a `&` with a false side is
            // false and a `|` with a true side is true, whatever the other side is.
            let mut decided: Vec<Option<bool>> = Vec::with_capacity(ast.nodes.len());
            for (node, written) in ast.nodes.iter().enumerate() {
                let known = program.constant(node).map(|value| value != 0.0);
                decided.push(known.or(match &written.kind {
                    NodeKind::Binary(op @ (BinaryOp::And | BinaryOp::Or), a, b) => {
                        let wins = *op == BinaryOp::Or;
                        match (decided[*a], decided[*b]) {
                            (Some(side), _) | (_, Some(side)) if side == wins => Some(wins),
                            (Some(_), Some(_)) => Some(!wins),
                            _ => None,
                        }
                    }
                    NodeKind::Unary(UnaryOp::Not, x) => decided[*x].map(|value| !value),
                    _ => None,
                }));
            }
            let mut seen = vec![false; ast.nodes.len()];
            let mut open = vec![ast.root];
            while let Some(node) = open.pop() {
                if std::mem::replace(&mut seen[node], true) {
                    continue;
                }
                match &ast.nodes[node].kind {
                    NodeKind::Param(name) => {
                        read.insert(name.as_str());
                    }
                    NodeKind::Unary(_, x) => open.push(*x),
                    NodeKind::Binary(op @ (BinaryOp::And | BinaryOp::Or), a, b) => {
                        // The side that decides alone: false of `&`, true of `|`.
                        let decides = |side: NodeId| decided[side] == Some(*op == BinaryOp::Or);
                        match (decides(*a), decides(*b)) {
                            (true, _) => open.push(*a),
                            (false, true) => open.push(*b),
                            (false, false) => open.extend([*a, *b]),
                        }
                    }
                    NodeKind::Binary(_, a, b) => open.extend([*a, *b]),
                    NodeKind::Call(_, arguments) => open.extend(arguments.iter().flatten()),
                    _ => {}
                }
            }
        }
        let mut unread: BTreeSet<&str> = written.difference(&read).copied().collect();
        unread.extend(self.chart_reads.iter().map(String::as_str));
        unread
    }

    /// The parameters only a `chart(…)` of the script reads ([`Definition::chart_reads`]).
    pub fn parameters_read_only_by_charts(&self) -> BTreeSet<&str> {
        self.chart_reads.iter().map(String::as_str).collect()
    }

    /// The declared parameters with their declared defaults, in declaration order.
    pub fn declared_parameters(&self) -> Vec<(&str, ParamValue)> {
        self.entry
            .parameters()
            .iter()
            .map(|p| (p.name.as_str(), p.default))
            .collect()
    }

    /// Parses and checks every role. `parameters` override declared defaults (the editor
    /// passes none; a Preview passes its explicit binding).
    pub fn compile(
        definition: &Definition,
        parameters: &[(&str, ParamValue)],
    ) -> Result<Strategy, Vec<RoleDiagnostic>> {
        let Checked {
            diagnostics,
            mut programs,
            threshold,
            snapshots,
            tracks,
            layers,
            buy_exit,
        } = Strategy::check(definition, parameters);
        if !diagnostics.is_empty() {
            return Err(diagnostics);
        }
        let mut take = |role| {
            programs
                .iter()
                .position(|(r, _)| *r == role)
                .map(|k| programs.remove(k).1)
        };
        let (mut exit_layer, mut exit1_layer) = (None, None);
        for (role, layer) in layers {
            match role {
                Role::Exit => exit_layer = Some(layer),
                Role::Exit1 => exit1_layer = Some(layer),
                _ => {}
            }
        }
        let mut stems: Vec<String> = Vec::new();
        if definition.filter.is_some() {
            stems.push(Role::Filter.code().to_owned());
        }
        stems.push(Role::Entry.code().to_owned());
        if definition.selection.is_some() {
            stems.push(Role::Selection.code().to_owned());
        }
        match &exit_layer {
            None => stems.push(Role::Exit.code().to_owned()),
            Some(layer) => stems.extend((0..layer.markets.len()).map(|k| format!("exit.m{k}"))),
        }
        if let Some(layer) = &exit1_layer {
            stems.extend((0..layer.markets.len()).map(|k| format!("exit1.m{k}")));
        }
        stems.extend((0..snapshots.len()).map(|k| format!("snap.{k}")));
        for (t, track) in tracks.iter().enumerate() {
            stems.extend((0..track.market_count()).map(|k| format!("track{t}.m{k}")));
        }
        if buy_exit.is_some() {
            stems.push(Role::Exit.code().to_owned());
        }
        Ok(Strategy {
            filter: take(Role::Filter),
            entry: take(Role::Entry).expect("entry compiled"),
            selection: take(Role::Selection),
            exit: take(Role::Exit).expect("exit compiled"),
            buy_exit,
            exit_held: take(Role::ExitHeld),
            exit1: take(Role::Exit1),
            exit_signal: take(Role::ExitSignal),
            exit_threshold: definition.exit_threshold,
            snapshots,
            tracks,
            entry_threshold: threshold.expect("threshold checked"),
            allocation: allocation(definition).expect("allocation checked"),
            exit_layer,
            exit1_layer,
            stems,
            chart_reads: definition.chart_reads.clone(),
        })
    }

    /// Every diagnostic of the definition, with the role programs that parsed (the
    /// editor's analysis reads their parameters and outlines even when other roles fail).
    pub fn check(definition: &Definition, parameters: &[(&str, ParamValue)]) -> Checked {
        let mut diagnostics: Vec<RoleDiagnostic> = Vec::new();
        let full = definition.declarations.trim_end();
        // The snapshot lines leave the DSL declarations as blank lines of the same length,
        // so that a span of the declarations is a span of the text the editor holds.
        let (without_tracks, track_lines) = split_lines(full, qrp_dsl::TRACK);
        let (declarations, lines) = split_lines(&without_tracks, qrp_dsl::SNAPSHOT);
        let declarations = declarations.as_str();
        let offset = declarations.chars().count() + 1;
        let mut compiled: Vec<(Role, Program)> = Vec::new();
        let mut typed = true;
        let mut snapshots: Vec<Snapshot> = Vec::new();
        let mut types = PositionTypes::default();
        let mut snapshots_compiled = true;
        for line in &lines {
            let located = |d: Diagnostic| {
                let span = if d.span.start >= offset {
                    Span::new(
                        line.expression + d.span.start - offset,
                        line.expression + d.span.end - offset,
                    )
                } else {
                    d.span
                };
                declared(Diagnostic { span, ..d })
            };
            let Some(name) = &line.name else {
                diagnostics.push(declared(Diagnostic::new(
                    "STRATEGY_SNAPSHOT_DECLARATION",
                    "snapshotは `snapshot 名前 = 式` の1行で宣言します（名前は英字・数字・_）",
                    line.span,
                )));
                snapshots_compiled = false;
                continue;
            };
            if types.snapshots.iter().any(|(n, _)| n == name) {
                diagnostics.push(declared(Diagnostic::new(
                    "STRATEGY_SNAPSHOT_DECLARATION",
                    format!("snapshot `{name}` が2回宣言されています"),
                    line.span,
                )));
                snapshots_compiled = false;
                continue;
            }
            let source = format!("{declarations}\n{}", line.text);
            match Program::compile_shared(&source, Mode::Strategy, parameters) {
                Ok(program) => {
                    let ty = program.output_type().clone();
                    let unit_ok = match &ty.kind {
                        Kind::Number(unit) => snapshot_unit(unit),
                        _ => false,
                    };
                    if ty.scope != Some(Scope::Instrument) || !unit_ok {
                        diagnostics.push(declared(Diagnostic::new(
                            "STRATEGY_SNAPSHOT_TYPE",
                            format!(
                                "snapshotは銘柄ごとの数値で、単位は Price<JPY>・AdjustedPrice<JPY>・Ratio・Int・PercentileRank のどれかにします（{ty}）"
                            ),
                            line.span,
                        )));
                        snapshots_compiled = false;
                        types.snapshots.push((name.clone(), Type::unknown()));
                        continue;
                    }
                    let per_share =
                        matches!(&ty.kind, Kind::Number(unit) if *unit == Unit::base(Base::Price));
                    types.snapshots.push((name.clone(), ty));
                    snapshots.push(Snapshot {
                        name: name.clone(),
                        program,
                        per_share,
                    });
                }
                Err(found) => {
                    for d in found {
                        let d = located(d);
                        if !diagnostics.contains(&d) {
                            diagnostics.push(d);
                        }
                    }
                    snapshots_compiled = false;
                    types.snapshots.push((name.clone(), Type::unknown()));
                }
            }
        }
        // The tracks read the market and the position's fields and snapshots, not the tracks.
        let mut tracks: Vec<Track> = Vec::new();
        let mut track_types: Vec<(String, Type)> = Vec::new();
        let mut tracks_compiled = true;
        for line in &track_lines {
            let located = |d: Diagnostic| {
                let span = if d.span.start >= offset {
                    Span::new(
                        line.expression + d.span.start - offset,
                        line.expression + d.span.end - offset,
                    )
                } else {
                    d.span
                };
                declared(Diagnostic { span, ..d })
            };
            let Some(name) = &line.name else {
                diagnostics.push(declared(Diagnostic::new(
                    "STRATEGY_TRACK_DECLARATION",
                    "trackは `track 名前 = max(式)` か `track 名前 = min(式)` の1行で宣言します（名前は英字・数字・_）",
                    line.span,
                )));
                tracks_compiled = false;
                continue;
            };
            if track_types.iter().any(|(n, _)| n == name) {
                diagnostics.push(declared(Diagnostic::new(
                    "STRATEGY_TRACK_DECLARATION",
                    format!("track `{name}` が2回宣言されています"),
                    line.span,
                )));
                tracks_compiled = false;
                continue;
            }
            let Some((max, value_text, when_text)) = unwrap_track(&line.text) else {
                diagnostics.push(declared(Diagnostic::new(
                    "STRATEGY_TRACK_DECLARATION",
                    "trackの式は `max(式)` か `min(式)`、続けて `when 条件` を書けます",
                    line.span,
                )));
                tracks_compiled = false;
                track_types.push((name.clone(), Type::unknown()));
                continue;
            };
            // The expression (a number) and the condition, each a layer over the shared
            // declarations.
            let layer_of = |text: &str, condition: bool| {
                let source = format!("{declarations}\n{text}");
                Program::compile_position(&source, parameters, &types).and_then(|program| {
                    let ty = program.output_type().clone();
                    let span = Span::new(offset, source.chars().count());
                    let fits = if condition {
                        ty.kind == Kind::Condition
                    } else {
                        matches!(&ty.kind, Kind::Number(unit) if snapshot_unit(unit))
                    };
                    if ty.scope != Some(Scope::Instrument) || !fits {
                        return Err(vec![if condition {
                            Diagnostic::new(
                                "STRATEGY_TRACK_TYPE",
                                format!("trackの `when` は銘柄ごとのConditionです（{ty}）"),
                                span,
                            )
                        } else {
                            Diagnostic::new(
                                "STRATEGY_TRACK_TYPE",
                                format!(
                                    "trackは銘柄ごとの数値で、単位は Price<JPY>・AdjustedPrice<JPY>・Ratio・Int・PercentileRank のどれかにします（{ty}）"
                                ),
                                span,
                            )
                        }]);
                    }
                    Layer::build(program, &source, declarations, parameters, &types)
                        .map(|layer| (layer, ty))
                })
            };
            let built = layer_of(&value_text, false).and_then(|(value, ty)| {
                let when = when_text
                    .as_deref()
                    .map(|text| layer_of(text, true).map(|(layer, _)| layer))
                    .transpose()?;
                Ok((value, when, ty))
            });
            match built {
                Ok((value, when, ty)) => {
                    let per_share =
                        matches!(&ty.kind, Kind::Number(unit) if *unit == Unit::base(Base::Price));
                    track_types.push((name.clone(), ty));
                    tracks.push(Track {
                        name: name.clone(),
                        max,
                        per_share,
                        value,
                        when,
                    });
                }
                Err(found) => {
                    for d in found {
                        let d = located(d);
                        if !diagnostics.contains(&d) {
                            diagnostics.push(d);
                        }
                    }
                    tracks_compiled = false;
                    track_types.push((name.clone(), Type::unknown()));
                }
            }
        }
        types.tracks = track_types;
        // Neither a score nor a condition is the script's `entry()`: every candidate with a price is
        // bought (strategy.md 4.1, 2026-11-08). The script's `entry` call is the explicit word for it.
        let entry = definition.entry_source();
        // The Exit Signal, checked alone so its diagnostics point into its own field. It cannot
        // read the held position: it has a value on the days not held, and a line on the chart.
        let exit_signal = definition.written_exit_signal().and_then(|signal| {
            let source = format!("{declarations}\n{signal}");
            match Program::compile_shared(&source, Mode::Strategy, parameters) {
                Ok(program) => {
                    let mut problems = role_type(Role::ExitSignal, &program);
                    if problems.is_empty() {
                        let root = program.source().ast.root;
                        let (low, high) = bounds(&program, root);
                        if !(low >= 0.0 && high <= 1.0) {
                            problems.push(Diagnostic::new(
                                "STRATEGY_EXIT_SIGNAL_UNBOUNDED",
                                format!(
                                    "Exit Signalの値が0〜1に収まることを確認できません（確認できた範囲 [{low}, {high}]）。linear_score等の*_score、rank、clip(x, 0, 1)で0〜1にしてください"
                                ),
                                program.source().ast.nodes[root].span,
                            ));
                        }
                    }
                    let clean = problems.is_empty();
                    diagnostics.extend(problems.into_iter().map(|d| locate(Role::ExitSignal, d, offset)));
                    clean.then_some(program)
                }
                Err(found) => {
                    diagnostics.extend(found.into_iter().map(|d| locate(Role::ExitSignal, d, offset)));
                    None
                }
            }
        });
        let exit_threshold = match (definition.written_exit_signal(), definition.exit_threshold) {
            (Some(_), Some(value)) if (0.0..=1.0).contains(&value) => Some(value),
            (Some(_), Some(_)) => {
                diagnostics.push(RoleDiagnostic {
                    role: Some(Role::ExitSignal),
                    diagnostic: Diagnostic::new(
                        "STRATEGY_EXIT_THRESHOLD_RANGE",
                        "Exit Signalの閾値は0〜1の数値にしてください",
                        Span::default(),
                    ),
                });
                None
            }
            (Some(_), None) => {
                diagnostics.push(RoleDiagnostic {
                    role: Some(Role::ExitSignal),
                    diagnostic: Diagnostic::new(
                        "STRATEGY_EXIT_THRESHOLD_REQUIRED",
                        "Exit Signalがあるときは閾値を入力してください",
                        Span::default(),
                    ),
                });
                None
            }
            (None, Some(_)) => {
                diagnostics.push(RoleDiagnostic {
                    role: Some(Role::ExitSignal),
                    diagnostic: Diagnostic::new(
                        "STRATEGY_EXIT_THRESHOLD_WITHOUT_SIGNAL",
                        "Exit Signalがないときは閾値を指定しません",
                        Span::default(),
                    ),
                });
                None
            }
            (None, None) => None,
        };
        // The Exit written first, so that a span of the combined text is a span of its field.
        let exit_written = !definition.exit.trim().is_empty();
        let held_written = definition
            .exit_held
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        let exit_source = match (
            definition.written_exit_signal(),
            &exit_signal,
            exit_threshold,
        ) {
            (Some(signal), Some(_), Some(value)) if exit_written => Some(format!(
                "{} | ({signal}) >= {value}",
                definition.exit.trim_end()
            )),
            (Some(signal), Some(_), Some(value)) => Some(format!("({signal}) >= {value}")),
            // The Exit Signal's diagnostics say why; an empty Exit is no problem of its own.
            (Some(_), _, _) if !exit_written => None,
            // Only an `exit_held` is written: there is no Exit of the market.
            (None, _, _) if !exit_written && held_written => None,
            _ => Some(definition.exit.clone()),
        };
        let roles = [
            (Role::Filter, definition.filter.as_deref()),
            (Role::Entry, Some(entry.as_str())),
            (Role::Selection, definition.selection.as_deref()),
            (Role::Exit, exit_source.as_deref()),
            (
                Role::ExitHeld,
                definition.exit_held.as_deref().filter(|_| held_written),
            ),
            (Role::Exit1, definition.exit1.as_deref()),
        ];
        let mut layers: Vec<(Role, Layer)> = Vec::new();
        for (role, expression) in roles {
            let Some(expression) = expression else {
                continue;
            };
            let source = format!("{declarations}\n{expression}");
            let result = match role {
                Role::Exit | Role::ExitHeld | Role::Exit1 => {
                    Program::compile_position(&source, parameters, &types)
                }
                _ => Program::compile_shared(&source, Mode::Strategy, parameters),
            };
            match result {
                Ok(program) => {
                    let mut problems = role_type(role, &program);
                    // The Exit of the market is the same for an instrument held or not, so it
                    // reads no position (strategy.md §4.5): what only a holding can say is an
                    // `exit_held`.
                    if role == Role::Exit && program.is_positional(program.source().ast.root) {
                        problems.push(Diagnostic::new(
                            "STRATEGY_EXIT_READS_POSITION",
                            "`exit` は保有を読めません（`position` は使えません）。保有中だけの条件は `exit_held(…)` に書きます",
                            program.source().ast.nodes[program.source().ast.root].span,
                        ));
                    }
                    typed &= problems.is_empty();
                    let clean = problems.is_empty();
                    diagnostics.extend(problems.into_iter().map(|d| locate(role, d, offset)));
                    // The exit1 is always a layer; the Exit becomes one below, with the
                    // `exit_held`.
                    let split = role == Role::Exit1;
                    if clean && split {
                        match Layer::build(
                            program.clone(),
                            &source,
                            declarations,
                            parameters,
                            &types,
                        ) {
                            Ok(layer) => layers.push((role, layer)),
                            Err(found) => {
                                typed = false;
                                diagnostics
                                    .extend(found.into_iter().map(|d| locate(role, d, offset)));
                            }
                        }
                    }
                    compiled.push((role, program));
                }
                Err(found) => {
                    for d in found {
                        let located = locate(role, d, offset);
                        if !diagnostics.contains(&located) {
                            diagnostics.push(located);
                        }
                    }
                }
            }
        }
        // Declarations are shared: each must be used by some role, snapshot (or the
        // threshold); each snapshot by the Exit or exit1.
        let threshold_name = match &definition.entry_threshold {
            Threshold::Parameter(name) => Some(name.as_str()),
            Threshold::Value(_) => None,
        };
        if compiled.len() == roles.iter().filter(|(_, e)| e.is_some()).count()
            && snapshots_compiled
            && tracks_compiled
            && let Some((_, first)) = compiled.first()
        {
            let mut params: BTreeSet<&str> = threshold_name.into_iter().collect();
            params.extend(definition.chart_reads.iter().map(String::as_str));
            let mut aliases: BTreeSet<&str> = BTreeSet::new();
            let mut snapped: BTreeSet<&str> = BTreeSet::new();
            let programs = compiled
                .iter()
                .flat_map(|(_, p)| std::iter::once(p).chain(p.population_programs()))
                .chain(snapshots.iter().map(|s| &s.program))
                .chain(tracks.iter().flat_map(|t| {
                    std::iter::once(t.value.program()).chain(t.when.iter().map(Layer::program))
                }));
            for program in programs {
                for node in &program.source().ast.nodes {
                    match &node.kind {
                        NodeKind::Param(name) => {
                            params.insert(name);
                        }
                        NodeKind::Field { alias, field } if alias == POSITION => {
                            if let Some(name) =
                                field.as_deref().and_then(|f| f.strip_prefix("snap."))
                            {
                                snapped.insert(name);
                            }
                        }
                        NodeKind::Field { alias, .. } => {
                            aliases.insert(alias);
                        }
                        _ => {}
                    }
                }
            }
            for param in first.parameters() {
                if !params.contains(param.name.as_str()) {
                    diagnostics.push(declared(Diagnostic::new(
                        "DSL_UNUSED_PARAMETER",
                        format!("parameter `${}` がどのroleでも使われていません", param.name),
                        param.span,
                    )));
                }
            }
            for decl in &first.source().decls {
                if !aliases.contains(decl.alias.as_str()) {
                    diagnostics.push(declared(Diagnostic::new(
                        "DSL_UNUSED_IMPORT",
                        format!("`{}` はどのroleでも使われていません", decl.alias),
                        decl.span,
                    )));
                }
            }
            for line in &lines {
                if let Some(name) = &line.name
                    && !snapped.contains(name.as_str())
                {
                    diagnostics.push(declared(Diagnostic::new(
                        "STRATEGY_SNAPSHOT_UNUSED",
                        format!(
                            "snapshot `{name}` はExitとexit1のどちらでも使われていません（`position.snap.{name}` で読みます）"
                        ),
                        line.span,
                    )));
                }
            }
        }
        // A track is read by the Exit or exit1 (a track cannot read another).
        for line in &track_lines {
            if let Some(name) = &line.name
                && tracks_compiled
                && compiled.len() == roles.iter().filter(|(_, e)| e.is_some()).count()
                && !compiled.iter().any(|(role, program)| {
                    matches!(role, Role::Exit | Role::ExitHeld | Role::Exit1)
                        && program.source().ast.nodes.iter().any(|node| {
                            matches!(&node.kind, NodeKind::Field { alias, field: Some(f) }
                                if alias == POSITION && f.strip_prefix("track.") == Some(name.as_str()))
                        })
                })
            {
                diagnostics.push(declared(Diagnostic::new(
                    "STRATEGY_TRACK_UNUSED",
                    format!(
                        "track `{name}` はExitとexit1のどちらでも使われていません（`position.track.{name}` で読みます）"
                    ),
                    line.span,
                )));
            }
        }
        if let Some((_, first)) = compiled.first() {
            for decl in &first.source().decls {
                if decl.alias == POSITION {
                    diagnostics.push(declared(Diagnostic::new(
                        "DSL_IMPORT_ALIAS_COLLISION",
                        "`position` は保有の値の名前なので、importの別名には使えません",
                        decl.span,
                    )));
                }
            }
        }
        // A `$name` threshold resolves against a compiled role. When no role compiled, the
        // role diagnostics say why, and a reference diagnostic would wrongly report a
        // declared parameter as undeclared.
        let unresolvable =
            compiled.is_empty() && matches!(definition.entry_threshold, Threshold::Parameter(_));
        let threshold = if unresolvable {
            None
        } else {
            match threshold(definition, compiled.first().map(|(_, p)| p)) {
                Ok(value) => Some(value),
                Err(d) => {
                    diagnostics.push(declared(d));
                    None
                }
            }
        };
        if let Err(found) = allocation(definition) {
            diagnostics.extend(found.into_iter().map(declared));
        }
        if let Some((_, entry)) = compiled.iter().find(|(role, _)| *role == Role::Entry)
            && typed
        {
            let (low, high) = bounds(entry, entry.source().ast.root);
            if !(low >= 0.0 && high <= 1.0) {
                let span = entry.source().ast.nodes[entry.source().ast.root].span;
                diagnostics.push(locate(
                    Role::Entry,
                    Diagnostic::new(
                        "STRATEGY_ENTRY_SCORE_UNBOUNDED",
                        format!(
                            "Entryの値が0〜1に収まることを確認できません（確認できた範囲 [{low}, {high}]）。linear_score等の*_score、rank、clip(x, 0, 1)で0〜1にしてください"
                        ),
                        span,
                    ),
                    offset,
                ));
            }
        }
        if let Some(program) = exit_signal {
            compiled.push((Role::ExitSignal, program));
        }
        // The Exit a held instrument is decided by: the Exit of the market and the `exit_held`
        // together (a `|`), as a layer. The Exit of the market alone stays a column of its own,
        // which an instrument not held is decided by.
        let mut buy_exit = None;
        let held = compiled.iter().any(|(role, _)| *role == Role::ExitHeld);
        if held && diagnostics.is_empty() {
            let market = compiled
                .iter()
                .position(|(role, _)| *role == Role::Exit)
                .map(|k| compiled.remove(k).1);
            let text = match (&market, exit_source.as_deref()) {
                (Some(_), Some(market_text)) => {
                    format!(
                        "{} | {}",
                        market_text.trim_end(),
                        definition.exit_held.as_deref().unwrap_or_default().trim()
                    )
                }
                _ => definition.exit_held.clone().unwrap_or_default(),
            };
            let source = format!("{declarations}\n{text}");
            let combined =
                Program::compile_position(&source, parameters, &types).and_then(|program| {
                    Layer::build(program.clone(), &source, declarations, parameters, &types)
                        .map(|layer| (program, layer))
                });
            match combined {
                Ok((program, layer)) => {
                    layers.push((Role::Exit, layer));
                    compiled.push((Role::Exit, program));
                    buy_exit = market;
                }
                Err(found) => {
                    // Each part checked on its own, so this says what the parts do not.
                    diagnostics
                        .extend(found.into_iter().map(|d| locate(Role::ExitHeld, d, offset)));
                    if let Some(market) = market {
                        compiled.push((Role::Exit, market));
                    }
                }
            }
        }
        Checked {
            diagnostics,
            programs: compiled,
            threshold,
            snapshots,
            tracks,
            layers,
            buy_exit,
        }
    }
}

/// The result of [`Strategy::check`].
#[derive(Clone, Debug)]
pub struct Checked {
    pub diagnostics: Vec<RoleDiagnostic>,
    /// The roles that parsed and type-checked as programs, in Filter, Entry, Exit, exit1
    /// order.
    pub programs: Vec<(Role, Program)>,
    /// The bound threshold when it is valid.
    pub threshold: Option<f64>,
    /// The snapshots that compiled with an allowed type.
    pub snapshots: Vec<Snapshot>,
    /// The tracks that compiled with an allowed type.
    pub tracks: Vec<Track>,
    pub(crate) layers: Vec<(Role, Layer)>,
    /// The Exit of the market alone, when an `exit_held` makes the Exit a layer and both are
    /// written (strategy.md §4.5).
    pub(crate) buy_exit: Option<Program>,
}

/// One `snapshot` or `track` line of the shared declarations.
struct SnapshotLine {
    /// `None` when the line is not `<keyword> <name> = <expression>`.
    name: Option<String>,
    /// The expression's text and its first char in the declarations.
    text: String,
    expression: usize,
    /// The line's span in the declarations.
    span: Span,
}

/// The declarations with every `keyword` (`snapshot`, `track`) line blanked (spaces), and
/// those lines.
fn split_lines(declarations: &str, keyword: &str) -> (String, Vec<SnapshotLine>) {
    let mut out = String::with_capacity(declarations.len());
    let mut lines = Vec::new();
    let mut at = 0;
    for (k, line) in declarations.split('\n').enumerate() {
        if k > 0 {
            out.push('\n');
            at += 1;
        }
        let length = line.chars().count();
        let trimmed = line.trim_start();
        let keyword = trimmed
            .strip_prefix(keyword)
            .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace));
        let Some(rest) = keyword else {
            out.push_str(line);
            at += length;
            continue;
        };
        out.extend(std::iter::repeat_n(' ', length));
        let span = Span::new(at, at + length);
        let before = length - rest.chars().count();
        let parsed = rest.split_once('=').and_then(|(name, expression)| {
            let name = name.trim();
            let mut chars = name.chars();
            let first = chars.next()?;
            ((first.is_ascii_alphabetic() || first == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !expression.trim().is_empty())
            .then(|| (name.to_owned(), expression))
        });
        lines.push(match parsed {
            Some((name, expression)) => {
                let skipped = rest.chars().count() - expression.chars().count();
                SnapshotLine {
                    name: Some(name),
                    text: expression.to_owned(),
                    expression: at + before + skipped,
                    span,
                }
            }
            None => SnapshotLine {
                name: None,
                text: String::new(),
                expression: at,
                span,
            },
        });
        at += length;
    }
    (out, lines)
}

/// The operation, the inner expression and the condition of a track's `max(<expression>)`
/// or `min(<expression>)` with an optional `when <condition>`, each text keeping the
/// declaration's length (what is not that part becomes spaces), so that spans stay those
/// of the declarations. `None` when the text has no such form.
fn unwrap_track(text: &str) -> Option<(bool, String, Option<String>)> {
    let chars: Vec<char> = text.chars().collect();
    let start = chars.iter().position(|c| !c.is_whitespace())?;
    let name: String = chars.get(start..start + 3)?.iter().collect();
    let max = match name.as_str() {
        "max" => true,
        "min" => false,
        _ => return None,
    };
    // Between the name and the parenthesis only spaces.
    let open = start + 3 + chars[start + 3..].iter().position(|c| !c.is_whitespace())?;
    if chars[open] != '(' {
        return None;
    }
    let mut depth = 0usize;
    let close = chars.iter().enumerate().skip(open).find_map(|(k, c)| {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
        None
    })?;
    let blank = |from: usize, to: usize| -> Vec<char> {
        chars
            .iter()
            .enumerate()
            .map(|(k, &c)| if (from..to).contains(&k) { ' ' } else { c })
            .collect()
    };
    let mut value = blank(0, open + 1);
    for c in &mut value[close..] {
        *c = ' ';
    }
    let rest = &chars[close + 1..];
    let first = rest.iter().position(|c| !c.is_whitespace());
    let when = match first {
        None => None,
        Some(f) => {
            let at = close + 1 + f;
            let keyword: String = chars.get(at..at + 4)?.iter().collect();
            if keyword != qrp_dsl::WHEN || !chars.get(at + 4).is_some_and(|c| c.is_whitespace()) {
                return None;
            }
            let condition = blank(0, at + 4);
            if condition[at + 4..].iter().all(|c| c.is_whitespace()) {
                return None;
            }
            Some(condition.into_iter().collect())
        }
    };
    Some((max, value.into_iter().collect(), when))
}

/// The units a snapshot may have: a price per share, a split-adjusted price, or a
/// dimensionless value.
fn snapshot_unit(unit: &Unit) -> bool {
    unit.is_ratio()
        || *unit == Unit::Int
        || *unit == Unit::base(Base::Price)
        || *unit == Unit::base(Base::AdjustedPrice)
        || *unit == Unit::base(Base::PercentileRank)
}

/// Whether a snapshot may have this type: a number per instrument in a unit
/// [`snapshot_unit`] allows (what `STRATEGY_SNAPSHOT_TYPE` checks).
pub fn snapshot_type_allowed(ty: &Type) -> bool {
    ty.scope == Some(Scope::Instrument)
        && matches!(&ty.kind, Kind::Number(unit) if snapshot_unit(unit))
}

fn declared(diagnostic: Diagnostic) -> RoleDiagnostic {
    RoleDiagnostic {
        role: None,
        diagnostic,
    }
}

/// Maps a span of `declarations + "\n" + expression` to the role expression, or to the
/// declarations when it lies there.
fn locate(role: Role, mut diagnostic: Diagnostic, offset: usize) -> RoleDiagnostic {
    if diagnostic.span.start >= offset {
        diagnostic.span = Span::new(diagnostic.span.start - offset, diagnostic.span.end - offset);
        RoleDiagnostic {
            role: Some(role),
            diagnostic,
        }
    } else {
        declared(diagnostic)
    }
}

/// Entry is a dimensionless Instrument score; Filter, Exit and exit1 are Instrument
/// Conditions.
fn role_type(role: Role, program: &Program) -> Vec<Diagnostic> {
    let root = program.source().ast.root;
    let span = program.source().ast.nodes[root].span;
    let ty = program.output_type();
    let mut out = Vec::new();
    if ty.scope != Some(Scope::Instrument) {
        out.push(Diagnostic::new(
            "DSL_OUTPUT_SCOPE_MISMATCH",
            format!("Strategyの式は銘柄ごとの系列でなければなりません（{ty}）"),
            span,
        ));
        return out;
    }
    match role {
        Role::Entry => {
            let dimensionless = match &ty.kind {
                Kind::Number(unit) => {
                    unit.is_ratio()
                        || *unit == qrp_dsl::Unit::Int
                        || *unit == qrp_dsl::Unit::base(qrp_dsl::Base::PercentileRank)
                }
                _ => false,
            };
            if !dimensionless {
                out.push(Diagnostic::new(
                    "STRATEGY_ENTRY_SCORE",
                    format!("Entryは単位のない0〜1の数値scoreでなければなりません（{ty}）"),
                    span,
                ));
            }
        }
        Role::ExitSignal => {
            let dimensionless = match &ty.kind {
                Kind::Number(unit) => {
                    unit.is_ratio()
                        || *unit == qrp_dsl::Unit::Int
                        || *unit == qrp_dsl::Unit::base(qrp_dsl::Base::PercentileRank)
                }
                _ => false,
            };
            if !dimensionless {
                out.push(Diagnostic::new(
                    "STRATEGY_EXIT_SIGNAL_SCORE",
                    format!("Exit Signalは単位のない0〜1の数値scoreでなければなりません（{ty}）"),
                    span,
                ));
            }
        }
        Role::Filter | Role::Selection | Role::Exit | Role::ExitHeld | Role::Exit1 => {
            if ty.kind != Kind::Condition {
                out.push(Diagnostic::new(
                    "STRATEGY_CONDITION",
                    format!("Filter・選別・Exit・exit1はConditionでなければなりません（{ty}）"),
                    span,
                ));
            }
        }
    }
    out.extend(program.adjusted_scale_output());
    out
}

/// The least share the first stage may sell (0.1%): the lots followed without the engine
/// (`qrp-qql`'s 1000) round a share to this, so a smaller one would sell nothing on that path
/// and something on the engine's (strategy.md §4.5).
pub const MIN_EXIT1_RATIO: f64 = 0.001;

/// The checked allocation: each stage's ratio (`exit1_ratio`, `exit_more_ratios`) finite in
/// [0.001, 1) and only with an `exit1`, at most four stages. The slots (`max_positions`) are
/// not the Strategy's: a run gives them (quantity-engine.md §4.8).
fn allocation(definition: &Definition) -> Result<Allocation, Vec<Diagnostic>> {
    let mut found = Vec::new();
    if definition.exit_more_ratios.len() > 3 {
        found.push(Diagnostic::new(
            "STRATEGY_EXIT1_RATIO",
            "売りの段は4つまでです（exit1〜exit4）",
            Span::default(),
        ));
    }
    for ratio in definition
        .exit1_ratio
        .into_iter()
        .chain(definition.exit_more_ratios.iter().flatten().copied())
    {
        if !(ratio.is_finite() && (MIN_EXIT1_RATIO..1.0).contains(&ratio)) {
            found.push(Diagnostic::new(
                "STRATEGY_EXIT1_RATIO",
                "exit1で売る割合は0.001以上1より小さい割合にしてください（例 0.3 は最初の買いの単元の30%。0.1%刻みで、省略は50%）",
                Span::default(),
            ));
        } else if definition.exit1.is_none() {
            found.push(Diagnostic::new(
                "STRATEGY_EXIT1_RATIO",
                "exit1で売る割合はexit1と一緒に指定してください",
                Span::default(),
            ));
        }
    }
    if found.is_empty() {
        let mut more = [None; 3];
        for (slot, ratio) in more.iter_mut().zip(&definition.exit_more_ratios) {
            *slot = *ratio;
        }
        Ok(Allocation {
            exit1_ratio: definition.exit1_ratio,
            exit_more_ratios: more,
            exit_stages: if definition.exit1.is_some() {
                1 + definition.exit_more_ratios.len() as u8
            } else {
                0
            },
            ..Allocation::default()
        })
    } else {
        Err(found)
    }
}

fn threshold(definition: &Definition, program: Option<&Program>) -> Result<f64, Diagnostic> {
    if definition.omits_signal() {
        return match definition.entry_threshold {
            Threshold::Value(v) if v == OMITTED_SIGNAL_THRESHOLD => Ok(v),
            _ => Err(Diagnostic::new(
                "STRATEGY_ENTRY_THRESHOLD_WITHOUT_SIGNAL",
                "Signalが空のとき購入閾値は指定できません",
                Span::default(),
            )),
        };
    }
    let range = |name: &str| {
        Diagnostic::new(
            "STRATEGY_ENTRY_THRESHOLD_RANGE",
            format!("購入閾値{name}は0〜1の有限数値にしてください"),
            Span::default(),
        )
    };
    let in_range = |v: f64| v.is_finite() && (0.0..=1.0).contains(&v);
    match &definition.entry_threshold {
        Threshold::Value(v) if in_range(*v) => Ok(*v),
        Threshold::Value(_) => Err(range("")),
        Threshold::Parameter(name) => {
            let reference = || {
                Diagnostic::new(
                    "STRATEGY_ENTRY_THRESHOLD_REFERENCE",
                    format!(
                        "購入閾値の${name}は共通宣言のNumber parameter（例 ${name}:0.5）である必要があります"
                    ),
                    Span::default(),
                )
            };
            let Some(program) = program else {
                return Err(reference());
            };
            let declaration = program
                .parameters()
                .iter()
                .find(|p| p.name == *name)
                .filter(|p| p.default.kind() == ParamKind::Number)
                .ok_or_else(reference)?;
            let number = |v: ParamValue| match v {
                ParamValue::Number(v) => v,
                ParamValue::Int(v) => v as f64,
                ParamValue::Bool(_) => f64::NAN,
            };
            let bound = program.parameter_value(name).map_or(f64::NAN, number);
            if !in_range(number(declaration.default)) || !in_range(bound) {
                return Err(range(&format!("の${name}")));
            }
            Ok(bound)
        }
    }
}

type Interval = (f64, f64);

const UNBOUNDED: Interval = (f64::NEG_INFINITY, f64::INFINITY);

fn point(value: f64) -> Interval {
    if value.is_finite() {
        (value, value)
    } else {
        UNBOUNDED
    }
}

/// Infinite bounds mean "unbounded"; values are finite reals, so 0 × ∞ is 0.
fn multiply(a: Interval, b: Interval) -> Interval {
    let products = [(a.0, b.0), (a.0, b.1), (a.1, b.0), (a.1, b.1)]
        .map(|(x, y)| if x == 0.0 || y == 0.0 { 0.0 } else { x * y });
    (
        products.iter().copied().fold(f64::INFINITY, f64::min),
        products.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    )
}

/// The value range of a node by interval analysis under the bound parameters
/// (strategy.md §4.1): score functions are [0,1], `rci` [-1,1], value-preserving functions
/// keep their `x`, `clip` intersects, `abs` and arithmetic follow interval rules, and
/// everything else (data, other functions) is unbounded.
fn bounds(program: &Program, node: usize) -> Interval {
    let nodes = &program.source().ast.nodes;
    match &nodes[node].kind {
        NodeKind::Literal(Literal::Int(v)) => point(*v as f64),
        NodeKind::Literal(Literal::Number(v)) => point(*v),
        NodeKind::Param(name) => match program.parameter_value(name) {
            Some(ParamValue::Int(v)) => point(v as f64),
            Some(ParamValue::Number(v)) => point(v),
            _ => UNBOUNDED,
        },
        NodeKind::Unary(UnaryOp::Neg, x) => {
            let (low, high) = bounds(program, *x);
            (-high, -low)
        }
        NodeKind::Binary(op, left, right) => {
            let (l, r) = (bounds(program, *left), bounds(program, *right));
            match op {
                qrp_dsl::BinaryOp::Add => (l.0 + r.0, l.1 + r.1),
                qrp_dsl::BinaryOp::Sub => (l.0 - r.1, l.1 - r.0),
                qrp_dsl::BinaryOp::Mul => multiply(l, r),
                qrp_dsl::BinaryOp::Div if r.0 <= 0.0 && 0.0 <= r.1 => UNBOUNDED,
                qrp_dsl::BinaryOp::Div => multiply(l, (1.0 / r.1, 1.0 / r.0)),
                _ => UNBOUNDED,
            }
        }
        NodeKind::Call(function, args) => {
            let arg = |k: usize| args.get(k).copied().flatten().map(|a| bounds(program, a));
            if matches!(
                function,
                Function::ValueWhen | Function::MinSince | Function::MaxSince | Function::MeanSince
            ) {
                // A value of `x` (or a mean of them) on earlier days.
                return arg(1).unwrap_or(UNBOUNDED);
            }
            if *function == Function::If {
                // The value of either branch.
                return match (arg(1), arg(2)) {
                    (Some(a), Some(b)) => (a.0.min(b.0), a.1.max(b.1)),
                    _ => UNBOUNDED,
                };
            }
            if *function == Function::Random {
                // [0, 1): the Entry `random(1)` is a score.
                return (0.0, 1.0);
            }
            let Some(x) = arg(0) else {
                return UNBOUNDED;
            };
            match function {
                Function::DigitalScore
                | Function::LinearScore
                | Function::NormalScore
                | Function::Rank
                | Function::GroupRank => (0.0, 1.0),
                Function::Rci => (-1.0, 1.0),
                Function::Lag
                | Function::MonthStart
                | Function::RollingMean
                | Function::RollingMin
                | Function::RollingMax
                | Function::RollingMedian
                | Function::Alma
                | Function::WilderMean
                | Function::Mean
                | Function::GroupMean => x,
                Function::Max | Function::Min => match arg(1) {
                    Some(y) if *function == Function::Max => (x.0.max(y.0), x.1.max(y.1)),
                    Some(y) => (x.0.min(y.0), x.1.min(y.1)),
                    None => UNBOUNDED,
                },
                Function::Clip => match (arg(1), arg(2)) {
                    (Some(lower), Some(upper)) => (x.0.max(lower.0), x.1.min(upper.1)),
                    _ => UNBOUNDED,
                },
                Function::Sign => (-1.0, 1.0),
                Function::Abs => {
                    let (low, high) = x;
                    if low >= 0.0 {
                        x
                    } else if high <= 0.0 {
                        (-high, -low)
                    } else {
                        (0.0, (-low).max(high))
                    }
                }
                _ => UNBOUNDED,
            }
        }
        _ => UNBOUNDED,
    }
}
