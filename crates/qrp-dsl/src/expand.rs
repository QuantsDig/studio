//! Calls of saved Features, expanded before checking (docs/spec/dsl.md §9).
//!
//! `rsi_wilder(px, Period=14)` (the latest visible version) and `rsi_wilder@2(px, Period=14)`
//! (version 2) stand for the saved Feature's expression with its inputs renamed to the
//! caller's aliases and its parameters replaced by the arguments. The call is replaced by
//! that expression, in parentheses, in the source text, before the source is parsed:
//! the checker, the canonical form and the evaluator see only the expanded text, so a call
//! and the same expression written by hand are the same program. Nothing here is read by
//! the evaluator, and the derived store's code tag does not cover this file.

use crate::check::Program;
use crate::diagnostic::{Diagnostic, Span};
use crate::functions::Function;
use crate::syntax::{
    Decl, Header, Mode, ParamKind, ParamValue, Tok, Token, parse_header, tokenize,
};

/// Feature calls nest at most this deep (a Feature calling a Feature calling…).
pub const MAX_CALL_DEPTH: usize = 8;
/// The expanded source is at most this many characters.
pub const MAX_EXPANDED_CHARS: usize = 20_000;

/// One saved version of a Feature, as the expander reads it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FeatureSource {
    pub feature_id: String,
    pub version: u32,
    pub name: String,
    /// The saved source (`$` lines, `input` lines, expression).
    pub source: String,
    /// The snapshots a part's export reads as `position.snap.<name>` (docs/spec/strategy.md
    /// 部品): each is a market expression with the export's signature. Empty for a Feature.
    pub snapshots: Vec<SnapshotSource>,
}

/// A snapshot a part's export reads: the name it is read by in the part, and its expression as
/// a Feature source (`$` lines, `input` lines, expression) with the export's signature.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SnapshotSource {
    pub name: String,
    pub source: String,
}

/// A `snapshot` declaration a call brought with it: the Strategy declares
/// `snapshot <name> = <expression>` once (calls that bring the same one share it).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hoisted {
    pub name: String,
    pub expression: String,
}

/// What a name (and version) resolves to.
pub enum Lookup {
    Found(FeatureSource),
    NotFound,
    /// More than one Feature has the name.
    Ambiguous,
}

/// The saved Features. `version` is `None` for the latest version that is not hidden.
pub trait FeatureLookup {
    fn find(&self, name: &str, version: Option<u32>) -> Lookup;
}

/// A lookup that finds nothing: sources without Feature calls expand to themselves.
pub struct NoFeatures;

impl FeatureLookup for NoFeatures {
    fn find(&self, _name: &str, _version: Option<u32>) -> Lookup {
        Lookup::NotFound
    }
}

/// One call that was expanded.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Call {
    pub name: String,
    pub feature_id: String,
    /// The version the call resolved to.
    pub version: u32,
    /// The call in the source as written.
    pub span: Span,
    /// The expression that stands for the call in the expanded source.
    pub expanded: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Region {
    /// The call in the source as written.
    written: Span,
    /// The expression that replaced it, in the expanded text.
    expanded: Span,
    label: String,
}

/// A source with its Feature calls expanded.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Expanded {
    pub text: String,
    pub calls: Vec<Call>,
    /// The snapshots the calls of parts bring (a position-reading export of a part that
    /// declares them), each in the order of the call that brought it, once.
    pub hoisted: Vec<Hoisted>,
    regions: Vec<Region>,
}

impl Expanded {
    fn unchanged(source: &str) -> Expanded {
        Expanded {
            text: source.to_owned(),
            calls: Vec::new(),
            hoisted: Vec::new(),
            regions: Vec::new(),
        }
    }

    /// Whether any call was expanded.
    pub fn is_expanded(&self) -> bool {
        !self.regions.is_empty()
    }

    fn position(&self, at: usize, end: bool) -> usize {
        let mut shift: isize = 0;
        for region in &self.regions {
            if at < region.expanded.start || (at == region.expanded.start && !end) {
                break;
            }
            if at < region.expanded.end || (at == region.expanded.end && end) {
                return if end {
                    region.written.end
                } else {
                    region.written.start
                };
            }
            shift = region.written.end as isize - region.expanded.end as isize;
        }
        (at as isize + shift) as usize
    }

    /// A span of the expanded text as a span of the source as written: a span inside an
    /// expanded call is the call.
    pub fn written_span(&self, span: Span) -> Span {
        let start = self.position(span.start, false);
        let end = self.position(span.end, true).max(start);
        Span::new(start, end)
    }

    /// The calls that were expanded, each as its span in the source as written, its span in the
    /// expanded text and the `name@version` it is said by.
    pub fn regions(&self) -> impl Iterator<Item = (Span, Span, &str)> {
        self.regions
            .iter()
            .map(|r| (r.written, r.expanded, r.label.as_str()))
    }

    /// A diagnostic of the expanded text as a diagnostic of the source as written. One
    /// that starts inside an expanded call is said to be inside it.
    pub fn locate(&self, diagnostic: Diagnostic) -> Diagnostic {
        let inside = self.regions.iter().find(|r| {
            r.expanded.start <= diagnostic.span.start && diagnostic.span.start < r.expanded.end
        });
        let message = match inside {
            Some(region) => format!("`{}` の中: {}", region.label, diagnostic.message),
            None => diagnostic.message,
        };
        Diagnostic {
            code: diagnostic.code,
            message,
            span: self.written_span(diagnostic.span),
        }
    }
}

/// Expands the Feature calls of `source` (a Strategy role's or a Feature's source, or a
/// QQL column: the declarations and the expression). A call that is not one of a saved
/// Feature, and a source whose header or tokens do not read, is left as it is for the
/// checker to report.
pub fn expand(
    source: &str,
    mode: Mode,
    lookup: &dyn FeatureLookup,
) -> Result<Expanded, Vec<Diagnostic>> {
    expand_in(source, mode, lookup, &mut Vec::new())
}

fn fail<T>(
    code: &'static str,
    message: impl Into<String>,
    span: Span,
) -> Result<T, Vec<Diagnostic>> {
    Err(vec![Diagnostic::new(code, message, span)])
}

fn expand_in(
    source: &str,
    mode: Mode,
    lookup: &dyn FeatureLookup,
    stack: &mut Vec<(String, u32)>,
) -> Result<Expanded, Vec<Diagnostic>> {
    let Ok(header) = parse_header(source, mode) else {
        return Ok(Expanded::unchanged(source));
    };
    let chars: Vec<char> = source.chars().collect();
    let expression: String = chars[header.offset.min(chars.len())..].iter().collect();
    let Ok(tokens) = tokenize(&expression, header.offset) else {
        return Ok(Expanded::unchanged(source));
    };

    let mut found: Vec<CallSite> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match call_site(&tokens, i) {
            Some(Ok(site)) => {
                i = site.close + 1;
                found.push(site);
            }
            Some(Err(diagnostic)) => return Err(vec![diagnostic]),
            None => i += 1,
        }
    }
    if found.is_empty() {
        return Ok(Expanded::unchanged(source));
    }

    let mut out = String::new();
    let mut out_chars = 0;
    let mut last = 0;
    let mut regions = Vec::new();
    let mut calls = Vec::new();
    let mut hoisted: Vec<Hoisted> = Vec::new();
    for site in &found {
        let written = Span::new(tokens[site.name].span.start, tokens[site.close].span.end);
        let found_feature = match lookup.find(&site.text, site.version) {
            Lookup::Found(feature) => feature,
            Lookup::NotFound if site.version.is_none() => continue,
            Lookup::NotFound => {
                return fail(
                    "DSL_FEATURE_NOT_FOUND",
                    format!(
                        "保存済みのFeature `{}@{}` はありません",
                        site.text,
                        site.version.unwrap_or_default()
                    ),
                    written,
                );
            }
            Lookup::Ambiguous => {
                return fail(
                    "DSL_FEATURE_AMBIGUOUS",
                    format!("`{}` という名前のFeatureが複数あります", site.text),
                    written,
                );
            }
        };
        // The snapshots the call reads: each bound with the call's arguments, named by what it
        // came to (so that two calls with other arguments declare two, and equal ones one).
        let mut snaps: Vec<(String, String)> = Vec::new();
        for snapshot in &found_feature.snapshots {
            let own = FeatureSource {
                source: snapshot.source.clone(),
                snapshots: Vec::new(),
                ..found_feature.clone()
            };
            let expression = bind(&header, &tokens, site, &own, lookup, stack, &[])
                .map_err(|diagnostics| relocate(diagnostics, written, &found_feature))?;
            let part = found_feature
                .name
                .split_once("__")
                .map_or(found_feature.name.as_str(), |(part, _)| part);
            let name = format!("{part}__{}_{}", snapshot.name, short_hash(&expression));
            if !hoisted.iter().any(|h| h.name == name) {
                hoisted.push(Hoisted {
                    name: name.clone(),
                    expression,
                });
            }
            snaps.push((snapshot.name.clone(), name));
        }
        let body = bind(
            &header,
            &tokens,
            site,
            &found_feature,
            lookup,
            stack,
            &snaps,
        )
        .map_err(|diagnostics| relocate(diagnostics, written, &found_feature))?;
        let label = format!("{}@{}", found_feature.name, found_feature.version);
        let before: String = chars[last..written.start].iter().collect();
        out.push_str(&before);
        out_chars += written.start - last;
        let start = out_chars;
        out.push_str(&body);
        out_chars += body.chars().count();
        regions.push(Region {
            written,
            expanded: Span::new(start, out_chars),
            label,
        });
        calls.push(Call {
            name: found_feature.name.clone(),
            feature_id: found_feature.feature_id.clone(),
            version: found_feature.version,
            span: written,
            expanded: body,
        });
        last = written.end;
    }
    if regions.is_empty() {
        return Ok(Expanded::unchanged(source));
    }
    let tail: String = chars[last..].iter().collect();
    out.push_str(&tail);
    out_chars += chars.len() - last;
    if out_chars > MAX_EXPANDED_CHARS {
        return fail(
            "DSL_FEATURE_TOO_LARGE",
            format!("Featureを展開した式が{MAX_EXPANDED_CHARS}文字を超えます"),
            Span::new(0, chars.len()),
        );
    }
    Ok(Expanded {
        text: out,
        calls,
        hoisted,
        regions,
    })
}

/// Eight hex digits of FNV-1a over `text`: a stable name for what a snapshot came to.
fn short_hash(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:08x}", hash >> 32 ^ (hash & 0xffff_ffff))
}

/// A diagnostic of a called Feature's own source, said at the call.
fn relocate(diagnostics: Vec<Diagnostic>, call: Span, feature: &FeatureSource) -> Vec<Diagnostic> {
    diagnostics
        .into_iter()
        .map(|d| {
            if d.span.start >= call.start && d.span.end <= call.end {
                d
            } else {
                Diagnostic::new(
                    d.code,
                    format!("`{}@{}` の中: {}", feature.name, feature.version, d.message),
                    call,
                )
            }
        })
        .collect()
}

/// A call in the token list: the indexes of its name token, `(` and `)`.
struct CallSite {
    name: usize,
    open: usize,
    close: usize,
    text: String,
    version: Option<u32>,
}

fn is_sym(token: &Token, symbol: &str) -> bool {
    matches!(token.tok, Tok::Sym(s) if s == symbol)
}

/// The call that starts at token `at`, if one does: a name that is not a built-in function
/// (and not a field or a named argument), an optional `@version`, then `(`.
fn call_site(tokens: &[Token], at: usize) -> Option<Result<CallSite, Diagnostic>> {
    let Tok::Ident(name) = &tokens[at].tok else {
        return None;
    };
    if Function::from_name(name).is_some() || (at > 0 && tokens[at - 1].tok == Tok::Dot) {
        return None;
    }
    let mut next = at + 1;
    let mut version = None;
    if tokens.get(next).is_some_and(|t| is_sym(t, "@")) {
        let invalid = |span: Span| {
            Some(Err(Diagnostic::new(
                "DSL_FEATURE_VERSION",
                "版は `名前@2(…)` のように正の整数で書きます",
                span,
            )))
        };
        let Some(Token {
            tok: Tok::Number(text),
            span,
        }) = tokens.get(next + 1)
        else {
            return invalid(tokens[next].span);
        };
        match text.parse::<u32>() {
            Ok(v) if v >= 1 && text.bytes().all(|b| b.is_ascii_digit()) => version = Some(v),
            _ => return invalid(*span),
        }
        next += 2;
    }
    if !tokens.get(next).is_some_and(|t| is_sym(t, "(")) {
        return version.map(|_| {
            Err(Diagnostic::new(
                "DSL_EXPECTED_TOKEN",
                "`(` が必要です",
                tokens.get(next).map_or(tokens[at].span, |t| t.span),
            ))
        });
    }
    let mut depth = 0usize;
    for (offset, token) in tokens[next..].iter().enumerate() {
        if is_sym(token, "(") {
            depth += 1;
        } else if is_sym(token, ")") {
            depth -= 1;
            if depth == 0 {
                return Some(Ok(CallSite {
                    name: at,
                    open: next,
                    close: next + offset,
                    text: name.clone(),
                    version,
                }));
            }
        }
    }
    None
}

/// One argument: its tokens.
enum Argument {
    Alias(String, Span),
    Named(String, Span, Value),
}

enum Value {
    Int(String),
    Number(String),
    Bool(bool),
    Parameter(String),
}

fn arguments(tokens: &[Token], site: &CallSite) -> Result<Vec<Argument>, Diagnostic> {
    let inner = &tokens[site.open + 1..site.close];
    let mut groups: Vec<&[Token]> = Vec::new();
    let mut depth = 0usize;
    let mut from = 0;
    for (i, token) in inner.iter().enumerate() {
        if is_sym(token, "(") {
            depth += 1;
        } else if is_sym(token, ")") {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && is_sym(token, ",") {
            groups.push(&inner[from..i]);
            from = i + 1;
        }
    }
    if !inner.is_empty() {
        groups.push(&inner[from..]);
    }
    let invalid = |span: Span| {
        Diagnostic::new(
            "DSL_FEATURE_ARGUMENT",
            "Featureの引数は、入力のalias、または `名前=数値・true・false・$parameter` です",
            span,
        )
    };
    let mut out = Vec::new();
    for group in groups {
        let span = match (group.first(), group.last()) {
            (Some(a), Some(b)) => a.span.to(b.span),
            _ => tokens[site.open].span,
        };
        match group {
            [
                Token {
                    tok: Tok::Ident(alias),
                    span,
                },
            ] => out.push(Argument::Alias(alias.clone(), *span)),
            [
                Token {
                    tok: Tok::Ident(name),
                    span: name_span,
                },
                eq,
                value @ ..,
            ] if is_sym(eq, "=") => {
                let value = match value {
                    [
                        Token {
                            tok: Tok::Number(n),
                            ..
                        },
                    ] => number_value(n, false),
                    [
                        minus,
                        Token {
                            tok: Tok::Number(n),
                            ..
                        },
                    ] if is_sym(minus, "-") => number_value(n, true),
                    [
                        Token {
                            tok: Tok::Ident(b), ..
                        },
                    ] if b == "true" || b == "false" => Value::Bool(b == "true"),
                    [
                        Token {
                            tok: Tok::Param(p), ..
                        },
                    ] => Value::Parameter(p.clone()),
                    _ => return Err(invalid(span)),
                };
                out.push(Argument::Named(name.clone(), *name_span, value));
            }
            _ => return Err(invalid(span)),
        }
    }
    Ok(out)
}

fn number_value(text: &str, negative: bool) -> Value {
    let sign = if negative { "-" } else { "" };
    if text.bytes().all(|b| b.is_ascii_digit()) {
        Value::Int(format!("{sign}{text}"))
    } else {
        Value::Number(format!("{sign}{text}"))
    }
}

fn parameter_text(value: ParamValue) -> String {
    match value {
        ParamValue::Int(v) => v.to_string(),
        ParamValue::Number(v) => format!("{v:?}"),
        ParamValue::Bool(v) => v.to_string(),
    }
}

fn wrapped(text: String) -> String {
    if text.starts_with('-') {
        format!("({text})")
    } else {
        text
    }
}

/// The expression of the Feature called at `site`, in the caller's aliases and with the
/// arguments for its parameters.
fn bind(
    caller: &Header,
    tokens: &[Token],
    site: &CallSite,
    feature: &FeatureSource,
    lookup: &dyn FeatureLookup,
    stack: &mut Vec<(String, u32)>,
    snaps: &[(String, String)],
) -> Result<String, Vec<Diagnostic>> {
    let written = Span::new(tokens[site.name].span.start, tokens[site.close].span.end);
    let key = (feature.feature_id.clone(), feature.version);
    if stack.contains(&key) {
        let path: Vec<String> = stack
            .iter()
            .map(|(id, version)| format!("{id}@{version}"))
            .chain([format!("{}@{}", key.0, key.1)])
            .collect();
        return fail(
            "DSL_FEATURE_CYCLE",
            format!("Featureの呼び出しが循環しています: {}", path.join(" → ")),
            written,
        );
    }
    if stack.len() >= MAX_CALL_DEPTH {
        return fail(
            "DSL_FEATURE_TOO_DEEP",
            format!("Featureの呼び出しが{MAX_CALL_DEPTH}段を超えています"),
            written,
        );
    }

    // The called Feature's own calls first: its source then reads as one expression.
    stack.push(key);
    let inner = expand_in(&feature.source, Mode::Feature, lookup, stack);
    stack.pop();
    let inner = inner?;
    let invalid = |d: Diagnostic| {
        vec![Diagnostic::new(
            "FEATURE_DEFINITION_INVALID",
            format!("保存した計算式が読めません（{}: {}）", d.code, d.message),
            written,
        )]
    };
    let callee = parse_header(&inner.text, Mode::Feature).map_err(invalid)?;
    let callee_chars: Vec<char> = inner.text.chars().collect();
    let body: String = callee_chars[callee.offset.min(callee_chars.len())..]
        .iter()
        .collect();
    let body_tokens = tokenize(&body, callee.offset).map_err(invalid)?;

    let arguments = arguments(tokens, site).map_err(|d| vec![d])?;
    let signature = || {
        let inputs: Vec<&str> = callee.decls.iter().map(|d| d.alias.as_str()).collect();
        let params: Vec<String> = callee
            .params
            .iter()
            .map(|p| format!("{}=…", p.name))
            .collect();
        format!(
            "({})",
            inputs
                .into_iter()
                .map(str::to_owned)
                .chain(params)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    let mut aliases: Vec<(&Decl, &str)> = Vec::new();
    let mut named: Vec<(&str, Span, &Value)> = Vec::new();
    for argument in &arguments {
        match argument {
            Argument::Alias(alias, span) => {
                if !named.is_empty() {
                    return fail(
                        "DSL_ARGUMENT_ORDER",
                        "入力のaliasはparameterの指定より前に書きます",
                        *span,
                    );
                }
                aliases.push((
                    callee.decls.get(aliases.len()).ok_or_else(|| {
                        vec![Diagnostic::new(
                            "DSL_INVALID_ARGUMENTS",
                            format!("`{}` の引数は {} です", feature.name, signature()),
                            written,
                        )]
                    })?,
                    alias,
                ));
            }
            Argument::Named(name, span, value) => {
                if named.iter().any(|(n, _, _)| n == name) {
                    return fail(
                        "DSL_DUPLICATE_ARGUMENT",
                        format!("引数 `{name}` が重複しています"),
                        *span,
                    );
                }
                named.push((name, *span, value));
            }
        }
    }
    if aliases.len() != callee.decls.len() {
        return fail(
            "DSL_INVALID_ARGUMENTS",
            format!("`{}` の引数は {} です", feature.name, signature()),
            written,
        );
    }

    // Callee alias -> caller alias.
    let mut rename: Vec<(&str, &str)> = Vec::new();
    for (callee_decl, given) in &aliases {
        let Some(own) = caller.decls.iter().find(|d| d.alias == *given) else {
            let at = arguments
                .iter()
                .find_map(|a| match a {
                    Argument::Alias(alias, span) if alias == given => Some(*span),
                    _ => None,
                })
                .unwrap_or(written);
            return fail(
                "DSL_UNKNOWN_NAME",
                format!("`{given}` は宣言した入力のaliasではありません"),
                at,
            );
        };
        if own.interface != callee_decl.interface {
            return fail(
                "DSL_FEATURE_INPUT_MISMATCH",
                format!(
                    "`{}` の入力 `{}` は {} のデータです。`{given}` は違います",
                    feature.name,
                    callee_decl.alias,
                    callee_decl.interface.interface_id()
                ),
                written,
            );
        }
        if own.primary != callee_decl.primary {
            let (want, got) = if callee_decl.primary {
                ("primary", "primaryでない")
            } else {
                ("primaryでない", "primary")
            };
            return fail(
                "DSL_FEATURE_PRIMARY_MISMATCH",
                format!(
                    "`{}` の入力 `{}` は{want}入力です。`{given}` は{got}入力なので、横断関数の母集団が変わります",
                    feature.name, callee_decl.alias
                ),
                written,
            );
        }
        rename.push((&callee_decl.alias, given));
    }

    // Parameter -> text.
    let mut texts: Vec<(&str, String)> = Vec::new();
    for param in &callee.params {
        let argument = named.iter().find(|(name, _, _)| *name == param.name);
        let text = match argument {
            None => wrapped(parameter_text(param.default)),
            Some((_, span, value)) => match (param.default.kind(), value) {
                (ParamKind::Int, Value::Int(v)) | (ParamKind::Number, Value::Number(v)) => {
                    wrapped(v.clone())
                }
                (ParamKind::Number, Value::Int(v)) => wrapped(format!("{v}.0")),
                (ParamKind::Bool, Value::Bool(b)) => b.to_string(),
                (kind, Value::Parameter(p)) => {
                    let own = caller.params.iter().find(|d| d.name == *p);
                    match own {
                        Some(own) if own.default.kind() == kind => format!("${p}"),
                        Some(_) => {
                            return fail(
                                "DSL_PARAMETER_TYPE",
                                format!(
                                    "`${p}` の型が `{}` の `{}` と違います（`{}` は{}です。`${p}` の宣言の値を{}と合います）",
                                    feature.name,
                                    param.name,
                                    param.name,
                                    match kind {
                                        ParamKind::Int => "整数",
                                        ParamKind::Number => "小数",
                                        ParamKind::Bool => "真偽値",
                                    },
                                    match kind {
                                        ParamKind::Int => "`9` のように小数点なしで書く",
                                        ParamKind::Number => "`9.0` のように小数点を付けて書く",
                                        ParamKind::Bool => "true か false にする",
                                    },
                                ),
                                *span,
                            );
                        }
                        None => {
                            return fail(
                                "DSL_UNDECLARED_PARAMETER",
                                format!("parameter `${p}` が宣言されていません"),
                                *span,
                            );
                        }
                    }
                }
                _ => {
                    return fail(
                        "DSL_PARAMETER_TYPE",
                        format!(
                            "`{}` の `{}` に渡せる値の型が違います",
                            feature.name, param.name
                        ),
                        *span,
                    );
                }
            },
        };
        texts.push((&param.name, text));
    }
    for (name, span, _) in &named {
        if !callee.params.iter().any(|p| p.name == *name) {
            return fail(
                "DSL_INVALID_ARGUMENTS",
                format!(
                    "`{}` に parameter `{name}` はありません。引数は {} です",
                    feature.name,
                    signature()
                ),
                *span,
            );
        }
    }

    // The called expression with its inputs and parameters replaced.
    let mut out = String::new();
    let mut last = callee.offset;
    for (i, token) in body_tokens.iter().enumerate() {
        let replacement = match &token.tok {
            Tok::Param(name) => texts
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, t)| t.as_str()),
            // `position.snap.<name>` of a snapshot the call brought: the name it was declared by.
            Tok::Ident(name)
                if !snaps.is_empty()
                    && i >= 4
                    && body_tokens[i - 1].tok == Tok::Dot
                    && body_tokens[i - 2].tok == Tok::Ident("snap".into())
                    && body_tokens[i - 3].tok == Tok::Dot
                    && body_tokens[i - 4].tok == Tok::Ident(crate::POSITION.into()) =>
            {
                snaps
                    .iter()
                    .find(|(from, _)| from == name)
                    .map(|(_, to)| to.as_str())
            }
            Tok::Ident(name) => {
                let after_dot = i > 0 && body_tokens[i - 1].tok == Tok::Dot;
                let is_name = body_tokens.get(i + 1).is_some_and(|t| is_sym(t, "="));
                if after_dot || is_name {
                    None
                } else {
                    rename
                        .iter()
                        .find(|(from, _)| from == name)
                        .map(|(_, to)| *to)
                }
            }
            _ => None,
        };
        if let Some(text) = replacement {
            let before: String = callee_chars[last..token.span.start].iter().collect();
            out.push_str(&before);
            out.push_str(text);
            last = token.span.end;
        }
    }
    let tail: String = callee_chars[last..].iter().collect();
    out.push_str(&tail);
    Ok(format!("({})", out.trim()))
}

/// A checked program and the expansion it was made from.
pub struct Compiled {
    pub program: Program,
    pub expanded: Expanded,
}

fn compiled(
    source: &str,
    mode: Mode,
    lookup: &dyn FeatureLookup,
    check: impl FnOnce(&str) -> Result<Program, Vec<Diagnostic>>,
) -> Result<Compiled, Vec<Diagnostic>> {
    let expanded = expand(source, mode, lookup)?;
    match check(&expanded.text) {
        Ok(program) => Ok(Compiled { program, expanded }),
        Err(diagnostics) => Err(diagnostics
            .into_iter()
            .map(|d| expanded.locate(d))
            .collect()),
    }
}

/// [`Program::compile`] of `source` with its Feature calls expanded. The diagnostics are
/// those of the source as written.
pub fn compile(
    source: &str,
    mode: Mode,
    values: &[(&str, ParamValue)],
    lookup: &dyn FeatureLookup,
) -> Result<Compiled, Vec<Diagnostic>> {
    compiled(source, mode, lookup, |text| {
        Program::compile(text, mode, values)
    })
}

/// [`Program::compile_shared`] of `source` with its Feature calls expanded.
pub fn compile_shared(
    source: &str,
    mode: Mode,
    values: &[(&str, ParamValue)],
    lookup: &dyn FeatureLookup,
) -> Result<Compiled, Vec<Diagnostic>> {
    compiled(source, mode, lookup, |text| {
        Program::compile_shared(text, mode, values)
    })
}

/// [`Program::compile_query`] of an expression of a QQL search with its Feature calls
/// expanded.
pub fn compile_query(
    source: &str,
    lookup: &dyn FeatureLookup,
) -> Result<Compiled, Vec<Diagnostic>> {
    compiled(source, Mode::Feature, lookup, Program::compile_query)
}

/// [`Program::compile_group_key`] of a Feature-mode `source` with its Feature calls expanded.
pub fn compile_group_key(
    source: &str,
    lookup: &dyn FeatureLookup,
) -> Result<Compiled, Vec<Diagnostic>> {
    compiled(source, Mode::Feature, lookup, Program::compile_group_key)
}
