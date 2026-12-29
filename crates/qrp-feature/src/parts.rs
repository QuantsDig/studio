//! Parts (docs/spec/strategy.md "部品"): a saved group of named expressions that a Strategy's
//! script calls with `use`. `data_root/parts/p<n>/<version>.json`, append-only, through
//! [`qrp_data::versions`] (the Feature store's mechanism).
//!
//! A part's source is a fragment of script: `$parameter` lines, `input` lines, variables
//! (`name = expression`, which may read earlier variables) and an `export` line. Each export
//! stands for its expression with the part's variables written out, so a part is a set of
//! Features with one signature (`partname__export`) that may also read `position`. The
//! expansion of a call is the Feature call's (qrp-dsl `expand`): the library lists every
//! export as a Feature source, so a script's `bb.breakout` (lowered to
//! `boll__breakout(s, N=$w)`) is replaced by the expression before the role is checked.

use std::path::Path;

use qrp_data::versions::{StoreError, VersionStore};
use qrp_dsl::expand::{self, FeatureLookup};
use qrp_dsl::{Diagnostic, Mode, Span};
use serde::{Deserialize, Serialize};

/// Between a part's name and an export's name in a call's name (`boll__breakout`).
pub const CALL_SEPARATOR: &str = "__";

/// The name of the Feature-like call of `export` of the part called `part`.
pub fn call_name(part: &str, export: &str) -> String {
    format!("{part}{CALL_SEPARATOR}{export}")
}

/// One saved version.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PartVersion {
    pub part_id: String,
    pub version: u32,
    pub name: String,
    pub description: String,
    /// The fragment of script, as entered.
    pub source: String,
    /// When it was saved (UTC, RFC 3339).
    pub saved_at: String,
    #[serde(skip_deserializing)]
    pub hidden: bool,
}

/// A part: its versions, oldest first.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Part {
    pub part_id: String,
    pub versions: Vec<PartVersion>,
}

/// What a save writes besides the identity the store assigns.
pub struct NewPart<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub source: &'a str,
    pub saved_at: &'a str,
}

type Result<T> = std::result::Result<T, StoreError>;

pub struct PartStore {
    store: VersionStore,
}

impl PartStore {
    pub fn new(data_root: &Path) -> PartStore {
        PartStore {
            store: VersionStore::new(data_root.join("parts"), 'p'),
        }
    }

    /// Every part, by `part_id` number, with every version (hidden ones included).
    pub fn list(&self) -> Result<Vec<Part>> {
        let mut parts = Vec::new();
        for part_id in self.store.ids()? {
            let versions = self
                .store
                .versions(&part_id)?
                .into_iter()
                .map(|n| self.get(&part_id, n))
                .collect::<Result<Vec<_>>>()?;
            if !versions.is_empty() {
                parts.push(Part { part_id, versions });
            }
        }
        Ok(parts)
    }

    pub fn get(&self, part_id: &str, version: u32) -> Result<PartVersion> {
        let mut saved: PartVersion = self.store.read(part_id, version)?;
        if saved.part_id != part_id || saved.version != version {
            return Err(StoreError::Corrupt(format!("{part_id}/{version}.json")));
        }
        saved.hidden = self.store.is_hidden(part_id, version);
        Ok(saved)
    }

    /// Appends a version: a new part when `part_id` is `None`, else the next version of it.
    pub fn save(&self, part_id: Option<&str>, new: &NewPart<'_>) -> Result<PartVersion> {
        self.store.append(part_id, |id, version| PartVersion {
            part_id: id.to_owned(),
            version,
            name: new.name.to_owned(),
            description: new.description.to_owned(),
            source: new.source.to_owned(),
            saved_at: new.saved_at.to_owned(),
            hidden: false,
        })
    }

    /// Marks one version hidden (not a deletion).
    pub fn hide(&self, part_id: &str, version: u32) -> Result<PartVersion> {
        self.store.hide(part_id, version)?;
        self.get(part_id, version)
    }
}

/// One exported expression.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Export {
    pub name: String,
    /// The expression with the part's variables written out.
    pub expression: String,
    /// Whether it reads `position.<field>` (it can stand only in `exit_held` and `exit1`).
    pub reads_position: bool,
    /// The names of the `$parameter`s the expression reads.
    pub parameters: Vec<String>,
    /// The part's snapshots the expression reads (`position.snap.<name>`), in the order of
    /// [`Compiled::snapshots`].
    pub snapshots: Vec<String>,
}

/// A snapshot a part declares (`snapshot <name> = <expression>`): a market value taken at the
/// decision that buys, kept while the position is held. Read by the part's exports that
/// read the position, as `position.snap.<name>`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PartSnapshot {
    pub name: String,
    /// The expression with the part's variables written out.
    pub expression: String,
    /// The names of the `$parameter`s the expression reads.
    pub parameters: Vec<String>,
}

/// A part's source, read.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Compiled {
    /// The `$name: value` lines, as written (the same for every export).
    pub parameters: Vec<String>,
    /// The `input …` lines, as written.
    pub inputs: Vec<String>,
    pub snapshots: Vec<PartSnapshot>,
    pub exports: Vec<Export>,
}

impl Compiled {
    /// The snapshots `export` reads, each as a source with the part's whole signature (the
    /// call that brings them binds them like the export itself).
    pub fn snapshot_sources(&self, export: &Export) -> Vec<qrp_dsl::expand::SnapshotSource> {
        export
            .snapshots
            .iter()
            .filter_map(|name| self.snapshots.iter().find(|s| s.name == *name))
            .map(|snapshot| {
                let mut source = String::new();
                for line in self.parameters.iter().chain(&self.inputs) {
                    source.push_str(line);
                    source.push('\n');
                }
                source.push_str(&snapshot.expression);
                qrp_dsl::expand::SnapshotSource {
                    name: snapshot.name.clone(),
                    source,
                }
            })
            .collect()
    }

    /// The source of `snapshot` with only the parameters it reads (what a Feature check
    /// accepts).
    pub fn checkable_snapshot(&self, snapshot: &PartSnapshot) -> String {
        let mut out = String::new();
        for line in &self.parameters {
            let name = line
                .trim_start_matches('$')
                .split(':')
                .next()
                .unwrap_or_default()
                .trim();
            if snapshot.parameters.iter().any(|p| p == name) {
                out.push_str(line);
                out.push('\n');
            }
        }
        for line in &self.inputs {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(&snapshot.expression);
        out
    }

    /// The source of `export` as a Feature (`$` lines, `input` lines, expression): every
    /// export has the part's whole signature, so one `use` line calls them all alike.
    pub fn feature_source(&self, export: &Export) -> String {
        let mut out = String::new();
        for line in self.parameters.iter().chain(&self.inputs) {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(&export.expression);
        out
    }

    /// The source of `export` with only the parameters it reads: what a Feature check
    /// accepts (a Feature refuses a parameter that the expression does not read).
    pub fn checkable_source(&self, export: &Export) -> String {
        let mut out = String::new();
        for line in &self.parameters {
            let name = line
                .trim_start_matches('$')
                .split(':')
                .next()
                .unwrap_or_default()
                .trim();
            if export.parameters.iter().any(|p| p == name) {
                out.push_str(line);
                out.push('\n');
            }
        }
        for line in &self.inputs {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(&export.expression);
        out
    }
}

fn fail<T>(code: &'static str, message: impl Into<String>, span: Span) -> Result2<T> {
    Err(vec![Diagnostic::new(code, message, span)])
}

type Result2<T> = std::result::Result<T, Vec<Diagnostic>>;

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `name` as a part's or an export's name: ASCII letters, digits and `_` (not starting with a
/// digit), and no `__` (which joins the two in a call).
pub fn is_part_name(name: &str) -> bool {
    !name.is_empty()
        && name.starts_with(is_ident_start)
        && name.chars().all(is_ident_char)
        && !name.contains(CALL_SEPARATOR)
        && !name.ends_with('_')
}

/// The statements of a fragment: the runs of lines that end outside parentheses, with the
/// `#` comments blanked.
fn statements(source: &str) -> Result2<Vec<(Span, String)>> {
    let chars: Vec<char> = source.chars().collect();
    let mut code = chars.clone();
    let (mut in_string, mut i) = (false, 0);
    while i < code.len() {
        match code[i] {
            '\n' => in_string = false,
            '"' => in_string = !in_string,
            '#' if !in_string => {
                while i < code.len() && code[i] != '\n' {
                    code[i] = ' ';
                    i += 1;
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    let mut out = Vec::new();
    let (mut depth, mut in_string, mut start) = (0usize, false, 0usize);
    for i in 0..=code.len() {
        let c = code.get(i).copied();
        match c {
            Some('"') => in_string = !in_string,
            Some('(') if !in_string => depth += 1,
            Some(')') if !in_string => {
                depth = depth.checked_sub(1).ok_or_else(|| {
                    vec![Diagnostic::new(
                        "PART_PARENTHESIS",
                        "対応する `(` のない `)` があります",
                        Span::new(i, i + 1),
                    )]
                })?;
            }
            Some('\n') => in_string = false,
            _ => {}
        }
        if c.is_none() || (c == Some('\n') && depth == 0) {
            let text: String = code[start..i].iter().collect();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let lead = text.chars().take_while(|c| c.is_whitespace()).count();
                let at = start + lead;
                out.push((
                    Span::new(at, at + trimmed.chars().count()),
                    trimmed.split_whitespace().collect::<Vec<_>>().join(" "),
                ));
            }
            start = i + 1;
        }
    }
    if depth > 0 {
        return fail(
            "PART_PARENTHESIS",
            "`(` が閉じられていません",
            Span::new(0, chars.len()),
        );
    }
    Ok(out)
}

/// Replaces the names of `known` variables in `body` by their expressions, in parentheses.
fn inline(body: &str, known: &[(String, String)]) -> String {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::new();
    let (mut i, mut in_string, mut last) = (0, false, 0);
    while i < chars.len() {
        let c = chars[i];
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
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '_' | '.'))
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
        while i < chars.len() && is_ident_char(chars[i]) {
            i += 1;
        }
        let name: String = chars[start..i].iter().collect();
        let before = chars[..start].iter().rev().find(|c| !c.is_whitespace());
        let after = chars[i..].iter().find(|c| !c.is_whitespace());
        if matches!(before, Some('$' | '.')) || matches!(after, Some('(' | '.' | '@')) {
            continue;
        }
        if let Some((_, expression)) = known.iter().find(|(n, _)| *n == name) {
            out.extend(&chars[last..start]);
            out.push('(');
            out.push_str(expression);
            out.push(')');
            last = i;
        }
    }
    out.extend(&chars[last..]);
    out
}

/// The identifiers of `text` (outside strings), with the character before and after each.
fn identifiers(text: &str) -> Vec<(String, Option<char>, Option<char>)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut in_string) = (0, false);
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            in_string = !in_string;
            i += 1;
        } else if in_string {
            i += 1;
        } else if c.is_ascii_digit() {
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '_' | '.'))
            {
                i += 1;
            }
        } else if is_ident_start(c) {
            let start = i;
            while i < chars.len() && is_ident_char(chars[i]) {
                i += 1;
            }
            let before = chars[..start].iter().rev().find(|c| !c.is_whitespace());
            let after = chars[i..].iter().find(|c| !c.is_whitespace());
            out.push((
                chars[start..i].iter().collect(),
                before.copied(),
                after.copied(),
            ));
        } else {
            i += 1;
        }
    }
    out
}

/// The names of `position.snap.<name>` in `text` (outside strings), in order, once each.
fn snapshots_read(text: &str) -> Vec<String> {
    let found = identifiers(text);
    // `identifiers` gives each name with its neighbours; a snapshot read is the three names
    // `position`, `snap`, `<name>` joined by dots.
    let mut out: Vec<String> = Vec::new();
    for window in found.windows(3) {
        let [
            (a, a_before, a_after),
            (b, b_before, b_after),
            (c, c_before, _),
        ] = window
        else {
            continue;
        };
        if a == "position"
            && *a_before != Some('.')
            && *a_after == Some('.')
            && b == "snap"
            && *b_before == Some('.')
            && *b_after == Some('.')
            && *c_before == Some('.')
            && !out.contains(c)
        {
            out.push(c.clone());
        }
    }
    out
}

fn parameters_read(expression: &str) -> Vec<String> {
    let chars: Vec<char> = expression.chars().collect();
    let mut out: Vec<String> = Vec::new();
    for (i, c) in chars.iter().enumerate() {
        if *c == '$' {
            let name: String = chars[i + 1..]
                .iter()
                .take_while(|c| is_ident_char(**c))
                .collect();
            if !name.is_empty() && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// Reads a part's source: its lines, and each export with the variables written out. The
/// refusals are `PART_*` (the source is the editor's text; spans are characters of it).
pub fn compile(source: &str) -> Result2<Compiled> {
    let mut parameters: Vec<String> = Vec::new();
    let mut inputs: Vec<String> = Vec::new();
    let mut aliases: Vec<String> = Vec::new();
    let mut parameter_names: Vec<String> = Vec::new();
    let mut variables: Vec<(String, String)> = Vec::new();
    let mut snapshots: Vec<PartSnapshot> = Vec::new();
    let mut exports: Vec<(String, Span)> = Vec::new();
    for (span, text) in statements(source)? {
        if let Some(rest) = text.strip_prefix('$') {
            let name = rest.split(':').next().unwrap_or_default().trim().to_owned();
            if name.is_empty() || !name.chars().all(is_ident_char) {
                return fail("PART_PARAMETER", "parameterは `$名前: 値` と書きます", span);
            }
            if parameter_names.contains(&name) {
                return fail(
                    "PART_PARAMETER",
                    format!("parameter `${name}` が2回宣言されています"),
                    span,
                );
            }
            parameter_names.push(name);
            parameters.push(text);
        } else if text.starts_with("input ") {
            let alias = text
                .split(':')
                .next()
                .and_then(|head| head.split_whitespace().last())
                .unwrap_or_default()
                .to_owned();
            if alias.is_empty() || !alias.chars().all(is_ident_char) {
                return fail(
                    "PART_INPUT",
                    "入力は `input primary 別名: equity_bar` と書きます",
                    span,
                );
            }
            aliases.push(alias);
            inputs.push(text);
        } else if text.starts_with('@') {
            // `@comment "…"`, `@label`, `@color`: notes on the variable that follows; they
            // mean nothing to the expansion.
            let attribute = text.split_whitespace().next().unwrap_or_default();
            if !matches!(attribute, "@comment" | "@label" | "@color") {
                return fail(
                    "PART_ATTRIBUTE",
                    format!(
                        "`{attribute}` という属性はありません（`@comment`・`@label`・`@color`）"
                    ),
                    span,
                );
            }
        } else if let Some(rest) = text.strip_prefix("snapshot ") {
            let Some((name, body)) = rest.split_once('=') else {
                return fail(
                    "PART_SNAPSHOT",
                    "snapshotは `snapshot 名前 = 式` と書きます",
                    span,
                );
            };
            let (name, body) = (name.trim(), body.trim());
            if body.is_empty() || !is_part_name(name) {
                return fail(
                    "PART_SNAPSHOT",
                    "snapshotは `snapshot 名前 = 式` と書きます（名前は英数字と `_`。`__` は含められません）",
                    span,
                );
            }
            if snapshots.iter().any(|s| s.name == name) {
                return fail(
                    "PART_SNAPSHOT",
                    format!("snapshot `{name}` が2回宣言されています"),
                    span,
                );
            }
            let expression = inline(body, &variables);
            if identifiers(&expression)
                .iter()
                .any(|(n, before, _)| n == "position" && *before != Some('.'))
            {
                return fail(
                    "PART_SNAPSHOT",
                    format!("snapshot `{name}` の式は市場の値で、`position` は読めません"),
                    span,
                );
            }
            snapshots.push(PartSnapshot {
                name: name.to_owned(),
                parameters: parameters_read(&expression),
                expression,
            });
        } else if let Some(rest) = text.strip_prefix("export ") {
            for name in rest.split(',').map(str::trim) {
                if !is_part_name(name) {
                    return fail(
                        "PART_EXPORT",
                        format!(
                            "`{name}` は公開する名前にできません（英数字と `_`。`__` は含められません）"
                        ),
                        span,
                    );
                }
                if exports.iter().any(|(n, _)| n == name) {
                    return fail(
                        "PART_EXPORT",
                        format!("`{name}` が2回公開されています"),
                        span,
                    );
                }
                exports.push((name.to_owned(), span));
            }
        } else if let Some((name, body)) = text.split_once(" = ").or_else(|| text.split_once('=')) {
            let name = name.trim();
            let body = body.trim_start_matches('=').trim();
            if body.is_empty() || !is_part_name(name) {
                return fail(
                    "PART_VARIABLE",
                    "変数は `名前 = 式` と書きます（名前は英数字と `_`。`__` は含められません）",
                    span,
                );
            }
            if matches!(name, "export" | "input" | "position")
                || aliases.iter().any(|a| a == name)
                || variables.iter().any(|(n, _)| n == name)
            {
                return fail(
                    "PART_VARIABLE",
                    format!(
                        "`{name}` は変数の名前にできません（予約語・入力の別名・定義済みの名前）"
                    ),
                    span,
                );
            }
            // A name that is read before it is defined is a mistake the checker would call an
            // unknown name later; tell the reader of the part here.
            variables.push((name.to_owned(), inline(body, &variables)));
        } else {
            return fail(
                "PART_STATEMENT",
                format!(
                    "読めない行です: `{text}`（`$名前: 値`・`input …`・`名前 = 式`・`export 名前, …` のどれか）"
                ),
                span,
            );
        }
    }
    if inputs.is_empty() {
        return fail(
            "PART_INPUT",
            "入力（`input primary s: equity_bar`）が必要です",
            Span::new(0, source.chars().count()),
        );
    }
    if exports.is_empty() {
        return fail(
            "PART_EXPORT",
            "公開する名前（`export 名前, …`）が必要です",
            Span::new(0, source.chars().count()),
        );
    }
    let mut out = Vec::new();
    for (name, span) in exports {
        let Some((_, expression)) = variables.iter().find(|(n, _)| *n == name) else {
            return fail(
                "PART_EXPORT",
                format!("公開する `{name}` が変数として定義されていません"),
                span,
            );
        };
        let reads_position = identifiers(expression).iter().any(|(n, before, after)| {
            n == "position" && *before != Some('.') && *after == Some('.')
        });
        let read = snapshots_read(expression);
        if let Some(unknown) = read
            .iter()
            .find(|n| !snapshots.iter().any(|s| s.name == **n))
        {
            return fail(
                "PART_SNAPSHOT",
                format!(
                    "`{name}` が読む `position.snap.{unknown}` は、この部品の `snapshot {unknown} = …` として宣言されていません"
                ),
                span,
            );
        }
        // In the order the part declares them, so that the same part always brings the same
        // lines.
        let ordered: Vec<String> = snapshots
            .iter()
            .filter(|s| read.contains(&s.name))
            .map(|s| s.name.clone())
            .collect();
        out.push(Export {
            name,
            expression: expression.clone(),
            reads_position,
            parameters: parameters_read(expression),
            snapshots: ordered,
        });
    }
    if let Some(unused) = snapshots
        .iter()
        .find(|s| !out.iter().any(|e| e.snapshots.contains(&s.name)))
    {
        return fail(
            "PART_SNAPSHOT_UNUSED",
            format!(
                "snapshot `{}` は、公開する式のどれも `position.snap.{}` で読んでいません",
                unused.name, unused.name
            ),
            Span::new(0, source.chars().count()),
        );
    }
    Ok(Compiled {
        parameters,
        inputs,
        snapshots,
        exports: out,
    })
}

/// Checks the exports that do not read `position` as Features (with the Feature calls they
/// make expanded); the ones that do are the caller's to check in a Strategy's role.
pub fn check_market_exports(compiled: &Compiled, lookup: &dyn FeatureLookup) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for snapshot in &compiled.snapshots {
        let source = compiled.checkable_snapshot(snapshot);
        if let Err(found) = expand::compile(&source, Mode::Feature, &[], lookup) {
            for d in found {
                diagnostics.push(Diagnostic::new(
                    d.code,
                    format!("snapshot `{}` の中: {}", snapshot.name, d.message),
                    Span::new(0, 0),
                ));
            }
        }
    }
    for export in compiled.exports.iter().filter(|e| !e.reads_position) {
        let source = compiled.checkable_source(export);
        if let Err(found) = expand::compile(&source, Mode::Feature, &[], lookup) {
            for d in found {
                diagnostics.push(Diagnostic::new(
                    d.code,
                    format!("`{}` の中: {}", export.name, d.message),
                    Span::new(0, 0),
                ));
            }
        }
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "\
$N: 20
$K: 2.0
input primary s: equity_bar

@comment \"移動平均\"
base = rolling_mean(s.close, $N)
band = base + $K * rolling_std(s.close, $N)
breakout = s.close > band
held = position.bars_held >= $N
export breakout, base, held
";

    #[test]
    fn the_variables_are_written_out_in_each_export() {
        let compiled = compile(SOURCE).unwrap();
        assert_eq!(compiled.parameters, ["$N: 20", "$K: 2.0"]);
        assert_eq!(compiled.inputs, ["input primary s: equity_bar"]);
        let by = |name: &str| compiled.exports.iter().find(|e| e.name == name).unwrap();
        assert_eq!(
            by("breakout").expression,
            "s.close > ((rolling_mean(s.close, $N)) + $K * rolling_std(s.close, $N))"
        );
        assert_eq!(by("breakout").parameters, ["N", "K"]);
        assert!(!by("breakout").reads_position);
        assert!(by("held").reads_position);
        assert_eq!(by("base").parameters, ["N"]);
        let source = compiled.feature_source(by("base"));
        assert!(source.starts_with("$N: 20\n$K: 2.0\ninput primary s: equity_bar\n"));
        // The checkable source keeps only the parameters the expression reads.
        assert_eq!(
            compiled.checkable_source(by("base")),
            "$N: 20\ninput primary s: equity_bar\nrolling_mean(s.close, $N)"
        );
    }

    #[test]
    fn a_source_that_is_not_a_part_is_refused() {
        let code = |source: &str| compile(source).unwrap_err()[0].code;
        assert_eq!(code("x = 1"), "PART_INPUT");
        assert_eq!(
            code("input primary s: equity_bar\nx = s.close"),
            "PART_EXPORT"
        );
        assert_eq!(
            code("input primary s: equity_bar\nx = s.close\nexport y"),
            "PART_EXPORT"
        );
        assert_eq!(
            code("input primary s: equity_bar\na__b = s.close\nexport a__b"),
            "PART_VARIABLE"
        );
        assert_eq!(
            code("input primary s: equity_bar\ns = s.close\nexport s"),
            "PART_VARIABLE"
        );
        assert_eq!(
            code("input primary s: equity_bar\nx = s.close\nexport x, x"),
            "PART_EXPORT"
        );
        assert_eq!(
            code("input primary s: equity_bar\nwhat is this"),
            "PART_STATEMENT"
        );
        assert_eq!(
            code("input primary s: equity_bar\n@nope \"x\"\nx = s.close\nexport x"),
            "PART_ATTRIBUTE"
        );
    }

    #[test]
    fn a_snapshot_is_declared_by_the_part_and_read_by_the_exports_that_name_it() {
        let source = "\
$N: 20
$Keep: 0.97
input primary s: equity_bar
lo = rolling_min(s.adj_close, $N)
snapshot base = lo
snapshot unused_by_all = lo
cut = s.adj_close < position.snap.base * $Keep
other = position.bars_held >= 5
export cut, other
";
        // A snapshot no export reads is refused, as the Strategy refuses one the Exit does not read.
        assert_eq!(compile(source).unwrap_err()[0].code, "PART_SNAPSHOT_UNUSED");
        let source = source.replace("snapshot unused_by_all = lo\n", "");
        let compiled = compile(&source).unwrap();
        assert_eq!(compiled.snapshots.len(), 1);
        assert_eq!(
            compiled.snapshots[0].expression,
            "(rolling_min(s.adj_close, $N))"
        );
        assert_eq!(compiled.snapshots[0].parameters, ["N"]);
        let by = |name: &str| compiled.exports.iter().find(|e| e.name == name).unwrap();
        assert_eq!(by("cut").snapshots, ["base"]);
        assert!(by("cut").reads_position);
        assert!(by("other").snapshots.is_empty());
        let sources = compiled.snapshot_sources(by("cut"));
        assert_eq!(sources.len(), 1);
        assert_eq!(
            sources[0].source,
            "$N: 20\n$Keep: 0.97\ninput primary s: equity_bar\n(rolling_min(s.adj_close, $N))"
        );
        assert!(compiled.snapshot_sources(by("other")).is_empty());
    }

    #[test]
    fn a_snapshot_that_is_not_the_parts_is_refused() {
        let code = |source: &str| compile(source).unwrap_err()[0].code;
        let head = "input primary s: equity_bar\n";
        assert_eq!(
            code(&format!("{head}x = s.close < position.snap.nope\nexport x")),
            "PART_SNAPSHOT"
        );
        assert_eq!(
            code(&format!(
                "{head}snapshot a = position.entry_price\nx = position.snap.a\nexport x"
            )),
            "PART_SNAPSHOT"
        );
        assert_eq!(
            code(&format!(
                "{head}snapshot a = s.close\nsnapshot a = s.open\nx = position.snap.a\nexport x"
            )),
            "PART_SNAPSHOT"
        );
        assert_eq!(
            code(&format!("{head}snapshot a\nexport a")),
            "PART_SNAPSHOT"
        );
    }

    #[test]
    fn the_part_and_export_names_join_into_one_call_name() {
        assert_eq!(call_name("boll", "breakout"), "boll__breakout");
        assert!(is_part_name("boll_breakout"));
        assert!(!is_part_name("a__b"));
        assert!(!is_part_name("1a"));
        assert!(!is_part_name("trailing_"));
    }

    #[test]
    fn the_store_appends_versions_and_hides() {
        let dir = tempfile::tempdir().unwrap();
        let store = PartStore::new(dir.path());
        assert!(store.list().unwrap().is_empty());
        let new = |source| NewPart {
            name: "boll",
            description: "d",
            source,
            saved_at: "2026-11-20T00:00:00Z",
        };
        let one = store.save(None, &new("one")).unwrap();
        assert_eq!((one.part_id.as_str(), one.version), ("p1", 1));
        let two = store.save(Some("p1"), &new("two")).unwrap();
        assert_eq!(two.version, 2);
        store.hide("p1", 2).unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].versions[1].hidden && !listed[0].versions[0].hidden);
    }
}
