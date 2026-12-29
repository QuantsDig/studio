//! `fx_search` (docs/spec/qql.md §2.10): a table of the bars of a currency pair whose columns
//! are DSL expressions over the bars (`input primary m: fx_bar`), filtered by a DSL condition,
//! with measure columns (what the price did after the bar) that only the aggregations may
//! read, grouped and aggregated here. The expressions are evaluated over every bar the view
//! holds, so a value does not depend on the period asked for; the rows are the bars of the
//! period where the condition is true.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use qrp_data::{Date, FxBar, FxBars, FxBarsRef, FxFrame, View, fx_clock};
use qrp_dsl::{BarColumn, BarProgram, FrameBars, JpDays, Kind, evaluate_frames};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::expr::{Agg, Token, parse_agg, reject_lookahead, tokenize};
use crate::fx::{Span, held, invalid, jst_text, limit_order, only_keys, span};
use crate::query::{list, strings, valid_name};
use crate::run::{MAX_GROUPS, number, quantile};

/// The one input of every expression of an `fx_search`.
pub const INPUT: &str = "input primary m: fx_bar";
/// The longest horizon of a measure, in bars.
pub const MAX_BAR_HORIZON: usize = 10_000;
/// The most bytes a run may hold by its estimate: the bars, the expressions' columns and the
/// measures' columns over every bar the view holds. It is what one unit of work (a thread
/// of a heavy job) may hold, under the 512MB of a unit (AGENTS.md §6): the rest is for
/// what the estimate does not count.
pub(crate) const HELD_BYTES: usize = 450_000_000;
/// A bar as the view reads it and as the run holds it (the time, eight prices and the count
/// of its minutes, twice).
pub(crate) const BAR_BYTES: usize = 150;
/// A bar as a run holds it when its expressions are worked out in chunks ([`CHUNK_BARS`]):
/// the bars' one copy (76 bytes) and what the result holds of every bar, the whole
/// evaluation's buffers not among them. Measured with `fx_sma` (docs/spec/verification.md
/// §3.5.1): a bar more adds 112 to 133 bytes to the peak with four columns of 9 bytes, so 76
/// to 97 bytes besides them.
pub(crate) const BAR_BYTES_IN_CHUNKS: usize = 114;
/// The columns the evaluation holds at once besides the ones it gives back.
pub(crate) const TRANSIENT_COLUMNS: usize = 4;
/// A column of an expression: a value and why it is unknown, per bar.
pub(crate) const CELL_BYTES: usize = 8 + std::mem::size_of::<Option<qrp_dsl::Reason>>();

/// The names a `let` or a `measure` cannot take.
const RESERVED: [&str; 4] = ["date", "time", "t", "m"];

/// The price a measure enters and leaves at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    /// The middle of BID and ASK both ways (no cost).
    Mid,
    /// Buys at the ASK, sells at the BID.
    Long,
    /// Sells at the BID, buys back at the ASK.
    Short,
}

/// A measure column: a value known only after the bar. The position opens at the next bar's
/// open; `h` counts the bars that exist after the bar (a weekend is stepped over).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Measure {
    /// `fwd_return(h)`, `fwd_return(h, long)`, `fwd_return(h, short)`: from the next bar's
    /// open to the close `h` bars after the bar.
    Return(usize, Side),
    /// `fwd_max_return(h)` / `fwd_min_return(h)`: the highest high / the lowest low (middle)
    /// of the next `h` bars over the next bar's open (middle), minus 1.
    Max(usize),
    Min(usize),
}

impl Measure {
    fn horizon(self) -> usize {
        match self {
            Measure::Return(h, _) | Measure::Max(h) | Measure::Min(h) => h,
        }
    }
}

/// A `group_by` key. The date and the time are of the bar's beginning in Japan.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Key {
    Year,
    Month,
    Date,
    Weekday,
    Hour,
    /// `key(x)`: the value of the DSL number when it is an integer (an index into the
    /// programs).
    Value(usize),
    /// `regime(c)`: the DSL condition's value.
    Regime(usize),
}

pub struct FxSearch {
    pub id: String,
    pub canonical: Value,
    span: Span,
    /// The `let` columns in the order of their names, then `where`, then the keys' expressions.
    programs: Vec<BarProgram>,
    /// Each `let`: its name and whether it is a Condition.
    lets: Vec<(String, bool)>,
    filter: Option<usize>,
    measures: Vec<(String, Measure)>,
    keys: Vec<(String, Key)>,
    aggs: Vec<(String, Agg)>,
    limit: usize,
    newest_first: bool,
}

fn measure(name: &str, text: &str) -> Result<Measure, QqlError> {
    let what = format!("measure `{text}`");
    let refuse = || {
        QqlError::new(
            "QQL_INVALID_EXPRESSION",
            format!(
                "{what}: fwd_return(h)、fwd_return(h, long)、fwd_return(h, short)、fwd_max_return(h)、fwd_min_return(h) のどれかで書きます（h は1〜{MAX_BAR_HORIZON}本の足。`{name}` はその列の名前）"
            ),
        )
    };
    let tokens = tokenize(text, &what)?;
    let (function, h, side) = match tokens.as_slice() {
        [
            Token::Ident(f),
            Token::Punct('('),
            Token::Number(h),
            Token::Punct(')'),
        ] => (f.as_str(), *h, None),
        [
            Token::Ident(f),
            Token::Punct('('),
            Token::Number(h),
            Token::Punct(','),
            Token::Ident(side),
            Token::Punct(')'),
        ] => (f.as_str(), *h, Some(side.as_str())),
        _ => return Err(refuse()),
    };
    if h.fract() != 0.0 || !(1.0..=MAX_BAR_HORIZON as f64).contains(&h) {
        return Err(refuse());
    }
    let h = h as usize;
    match (function, side) {
        ("fwd_return", None) => Ok(Measure::Return(h, Side::Mid)),
        ("fwd_return", Some("long")) => Ok(Measure::Return(h, Side::Long)),
        ("fwd_return", Some("short")) => Ok(Measure::Return(h, Side::Short)),
        ("fwd_max_return", None) => Ok(Measure::Max(h)),
        ("fwd_min_return", None) => Ok(Measure::Min(h)),
        _ => Err(refuse()),
    }
}

/// A `group_by` entry: the key, or the DSL text of `key(...)` / `regime(...)`.
enum KeySpec {
    Plain(Key),
    Value(String),
    Regime(String),
}

fn key(text: &str) -> Result<KeySpec, QqlError> {
    let refuse = || {
        QqlError::new(
            "QQL_INVALID_GROUP_BY",
            format!(
                "group_by `{text}`: year(date)、month(date)、date、weekday(date)、hour(time)（どれも足の始まりの日本時間）、key(整数の式)、regime(条件式) のどれかで書きます"
            ),
        )
    };
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    match compact.as_str() {
        "year(date)" => return Ok(KeySpec::Plain(Key::Year)),
        "month(date)" => return Ok(KeySpec::Plain(Key::Month)),
        "date" => return Ok(KeySpec::Plain(Key::Date)),
        "weekday(date)" => return Ok(KeySpec::Plain(Key::Weekday)),
        "hour(time)" => return Ok(KeySpec::Plain(Key::Hour)),
        _ => {}
    }
    let (name, rest) = text.split_once('(').ok_or_else(refuse)?;
    let inner = rest.trim_end().strip_suffix(')').ok_or_else(refuse)?.trim();
    match name.trim() {
        // An empty argument is told as such, with what goes there (not only the list of the keys).
        "key" if inner.is_empty() => Err(QqlError::new(
            "QQL_INVALID_GROUP_BY",
            format!(
                "group_by `{text}`: key( ) の中が空です。グループにする整数の式を書きます（式の値そのものがグループの名前になります。例: key(m.weekday)）"
            ),
        )),
        "regime" if inner.is_empty() => Err(QqlError::new(
            "QQL_INVALID_GROUP_BY",
            format!(
                "group_by `{text}`: regime( ) の中が空です。条件式を書きます（例: regime(m.close > m.open)）"
            ),
        )),
        "key" if !inner.is_empty() => Ok(KeySpec::Value(inner.to_owned())),
        "regime" if !inner.is_empty() => Ok(KeySpec::Regime(inner.to_owned())),
        _ => Err(refuse()),
    }
}

/// The program of DSL text over the bars, and whether it is a Condition (`want`: whether it
/// must be one, or must be a number).
pub(crate) fn program(
    place: &str,
    text: &str,
    want: Option<bool>,
) -> Result<(BarProgram, bool), QqlError> {
    program_after(place, "", text, want)
}

/// [`program`] of `text` after the `carry` lines `rows` (each ended by a line break; none
/// for an expression that reads no row).
fn program_after(
    place: &str,
    rows: &str,
    text: &str,
    want: Option<bool>,
) -> Result<(BarProgram, bool), QqlError> {
    let reads = |name: &str| reads_frame(text, name) || reads_frame(rows, name);
    let source = format!("{}\n{rows}{text}", header(&reads));
    let program = match Compiled::get(&source) {
        Some(program) => program,
        None => {
            let program = BarProgram::compile(&source, &[])
                .map_err(|d| QqlError::new(d[0].code, format!("{place}: {}", d[0].message)))?;
            // What it reads beside its own bars is found here, once for every copy.
            program.frames();
            Compiled::put(source, program)
        }
    };
    wanted(place, program, want)
}

/// The names by which an expression over bars reads something other than its own bars: the
/// longer frames, then the pairs.
fn input_names() -> impl Iterator<Item = String> {
    FxFrame::ALL
        .into_iter()
        .map(|frame| frame.name().to_owned())
        .chain(
            qrp_data::FX_REAL_PAIRS
                .iter()
                .map(|pair| pair.replace('_', "").to_ascii_lowercase()),
        )
}

/// The declarations before an expression. A longer frame is an input named by the frame,
/// declared only where the expression reads it (`reads`; an expression that reads none is
/// the program it always was). A pair too: `eurusd.close` reads the bars of EUR_USD.
fn header(reads: &dyn Fn(&str) -> bool) -> String {
    let mut header = String::from(INPUT);
    for name in input_names() {
        if reads(&name) {
            header.push_str(&format!("\ninput {name}: fx_bar"));
        }
    }
    header
}

/// `program` and whether it is a Condition, or the refusal when `want` says otherwise.
fn wanted(
    place: &str,
    program: BarProgram,
    want: Option<bool>,
) -> Result<(BarProgram, bool), QqlError> {
    let condition = match program.output_type().kind {
        Kind::Condition => true,
        Kind::Number(_) => false,
        _ => {
            return Err(QqlError::new(
                "QQL_INVALID_EXPRESSION",
                format!("{place}: 数値か条件の式を書きます"),
            ));
        }
    };
    match want {
        Some(true) if !condition => Err(QqlError::new(
            "QQL_INVALID_EXPRESSION",
            format!("{place}: 条件の式を書きます（例: m.close > rolling_mean(m.close, 20)）"),
        )),
        Some(false) if condition => Err(QqlError::new(
            "QQL_INVALID_EXPRESSION",
            format!("{place}: 数値の式を書きます"),
        )),
        _ => Ok((program, condition)),
    }
}

/// The `let`s of a query over bars, for the expressions that read them by name.
///
/// A `let` is text put into its readers (in parentheses). Written out so, a rule that reads
/// a few names that read others is the same text many times over, and reading it costs more
/// than running it. So each `let` is compiled once and its readers take its tree by the
/// name ([`BarProgram::compile_naming`]): the same program, without the text. Where that
/// does not go through, the text is written out and read as before (so what is refused, and
/// with which words, is what it was).
pub(crate) struct Lets {
    /// Every `let` with the others it reads written out. Not the `carry` rows: a row is
    /// read by its name.
    expanded: BTreeMap<String, String>,
    named: Option<BTreeMap<String, Named>>,
    /// The `carry` rows ([`carry_row`]), in the order they are written before an expression
    /// (a row after the rows it reads at the same bar): the name, the line, and the rows
    /// it reads (at the same bar or through `prev`).
    rows: Vec<(String, String, BTreeSet<String>)>,
}

/// `carry 式 from 初めの式` of a `let`: a row carried from bar to bar (docs/spec/dsl.md
/// §3 `carry`), its expression and what it is from. `None` for any other text.
pub(crate) fn carry_row(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim().strip_prefix("carry")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    qrp_strategy::fx_script::split_from(rest)
}

/// The rows `text` reads through `prev` (`prev.name`, `prev(name, k)`), among `rows`.
fn prev_reads<'a, T>(text: &'a str, rows: &BTreeMap<String, T>) -> Vec<&'a str> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = Vec::new();
    for (at, _) in text.match_indices("prev") {
        if text[..at].chars().next_back().is_some_and(word) {
            continue;
        }
        let after = text[at + 4..].trim_start();
        let Some(after) = after.strip_prefix(['.', '(']) else {
            continue;
        };
        let after = after.trim_start();
        let name = &after[..after.find(|c| !word(c)).unwrap_or(after.len())];
        if rows.contains_key(name) {
            out.push(name);
        }
    }
    out
}

/// A `let` compiled.
struct Named {
    program: BarProgram,
    /// The inputs it reads beside its own bars ([`input_names`]), its parts' included.
    reads: BTreeSet<String>,
}

impl Lets {
    /// Checks the `let`s, each on its own too, so that a wrong one is refused even when
    /// nothing reads it.
    pub(crate) fn of(lets: &BTreeMap<String, String>) -> Result<Lets, QqlError> {
        if lets.values().any(|text| carry_row(text).is_some()) {
            return Lets::carrying(lets);
        }
        let expanded = crate::query::expand_lets(lets)?;
        let mut named = BTreeMap::new();
        let built = lets
            .keys()
            .all(|name| Lets::name(name, lets, &mut named).is_some());
        if !built {
            for (name, text) in &expanded {
                program(&format!("let `{name}`"), text, None)?;
            }
        }
        Ok(Lets {
            expanded,
            named: built.then_some(named),
            rows: Vec::new(),
        })
    }

    /// [`Lets::of`] where some `let` is a `carry` row. The other `let`s are text put into
    /// their readers as ever (a row's expression included); a row stays a name, and the
    /// rows an expression reads are written before it as `carry` lines.
    fn carrying(lets: &BTreeMap<String, String>) -> Result<Lets, QqlError> {
        let (carried, plain): (BTreeMap<String, String>, BTreeMap<String, String>) = lets
            .iter()
            .map(|(name, text)| (name.clone(), text.clone()))
            .partition(|(_, text)| carry_row(text).is_some());
        let expanded = crate::query::expand_lets(&plain)?;
        // Each row with the `let`s it reads written out, and the rows it reads.
        let mut lines = BTreeMap::new();
        let mut same_bar = BTreeMap::new();
        for (name, text) in &carried {
            let (row, first) = carry_row(text).expect("a row");
            let one_line =
                |text: &str| crate::expr::substitute(text, &expanded).replace(['\n', '\r'], " ");
            let (row, first) = (one_line(row), one_line(first));
            let at_bar: BTreeSet<String> = crate::expr::let_spans(&row, &carried)
                .into_iter()
                .map(|(start, end)| row[start..end].to_owned())
                .collect();
            let mut reads = at_bar.clone();
            reads.extend(prev_reads(&row, &carried).into_iter().map(str::to_owned));
            // What a row is from reads no row: one named there is declared, so that the
            // refusal says so.
            reads.extend(
                crate::expr::let_spans(&first, &carried)
                    .into_iter()
                    .map(|(start, end)| first[start..end].to_owned()),
            );
            reads.remove(name);
            same_bar.insert(name.clone(), at_bar);
            lines.insert(
                name.clone(),
                (format!("carry {name} = {row} from {first}\n"), reads),
            );
        }
        // A row is written after the rows it reads at the same bar; among the rows that
        // may come next, the first by name.
        let mut rows: Vec<(String, String, BTreeSet<String>)> = Vec::new();
        while rows.len() < carried.len() {
            let placed = |name: &String| rows.iter().any(|(n, _, _)| n == name);
            let next = carried.keys().find(|name| {
                !placed(name)
                    && same_bar[*name]
                        .iter()
                        .all(|read| read == *name || placed(read))
            });
            let Some(next) = next else {
                let left: Vec<&str> = carried
                    .keys()
                    .filter(|name| !placed(name))
                    .map(String::as_str)
                    .collect();
                return Err(QqlError::new(
                    "QQL_LET_CYCLE",
                    format!(
                        "carry の行が同じ足で互いを読んでいます: {}（1本前の値は `prev.名前` で読みます）",
                        left.join("、")
                    ),
                ));
            };
            let (line, reads) = lines.remove(next).expect("a row not placed");
            rows.push((next.clone(), line, reads));
        }
        let lets = Lets {
            expanded,
            named: None,
            rows,
        };
        // Each is checked on its own too, so that a wrong one is refused even when nothing
        // reads it.
        for name in lets.rows.iter().map(|(name, _, _)| name) {
            lets.program(&format!("let `{name}`"), name, None)?;
        }
        for name in lets.expanded.keys() {
            lets.program(&format!("let `{name}`"), name, None)?;
        }
        Ok(lets)
    }

    /// The `carry` lines before `text` (the `let`s written out already): the rows it
    /// reads, and the rows those read.
    fn lines_before(&self, text: &str) -> String {
        if self.rows.is_empty() {
            return String::new();
        }
        let names: BTreeMap<String, ()> =
            self.rows.iter().map(|(n, _, _)| (n.clone(), ())).collect();
        let mut wanted: BTreeSet<String> = crate::expr::let_spans(text, &names)
            .into_iter()
            .map(|(start, end)| text[start..end].to_owned())
            .collect();
        let mut open: Vec<String> = wanted.iter().cloned().collect();
        while let Some(name) = open.pop() {
            let (_, _, reads) = self
                .rows
                .iter()
                .find(|(n, _, _)| *n == name)
                .expect("a row");
            for read in reads {
                if wanted.insert(read.clone()) {
                    open.push(read.clone());
                }
            }
        }
        self.rows
            .iter()
            .filter(|(name, _, _)| wanted.contains(name))
            .map(|(_, line, _)| line.as_str())
            .collect()
    }

    /// Compiles the `let` `name` after the ones it reads (they do not go round: the
    /// expansion found no cycle).
    fn name(
        name: &str,
        lets: &BTreeMap<String, String>,
        named: &mut BTreeMap<String, Named>,
    ) -> Option<()> {
        if named.contains_key(name) {
            return Some(());
        }
        let text = &lets[name];
        for (start, end) in crate::expr::let_spans(text, lets) {
            Lets::name(&text[start..end], lets, named)?;
        }
        let (program, reads) = naming(text, named)?;
        named.insert(name.to_owned(), Named { program, reads });
        Some(())
    }

    /// [`program`] of `text`, which may read the `let`s by name.
    pub(crate) fn program(
        &self,
        place: &str,
        text: &str,
        want: Option<bool>,
    ) -> Result<(BarProgram, bool), QqlError> {
        if let Some(named) = &self.named
            && let Some((found, _)) = naming(text, named)
            && let Ok(found) = wanted(place, found, want)
        {
            // The same expression as the text written out gives.
            debug_assert!(
                program(place, &crate::expr::substitute(text, &self.expanded), want)
                    .is_ok_and(|(written, _)| written.canonical() == found.0.canonical()),
                "{place}"
            );
            return Ok(found);
        }
        let written = crate::expr::substitute(text, &self.expanded);
        program_after(place, &self.lines_before(&written), &written, want)
    }
}

/// The program of `text` with the `let`s it names taken as compiled, and the inputs it
/// reads; `None` where it cannot be made so (the caller reads the text written out).
fn naming(text: &str, named: &BTreeMap<String, Named>) -> Option<(BarProgram, BTreeSet<String>)> {
    let spans = crate::expr::let_spans(text, named);
    // The parts in the order first named, and each place by its range in characters.
    let mut parts: Vec<&str> = Vec::new();
    let mut refs = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        let name = &text[start..end];
        let which = parts.iter().position(|p| *p == name).unwrap_or_else(|| {
            parts.push(name);
            parts.len() - 1
        });
        let at = |byte: usize| text[..byte].chars().count();
        refs.push((at(start), at(end), which));
    }
    let mut reads: BTreeSet<String> = input_names()
        .filter(|name| reads_frame(text, name))
        .collect();
    for part in &parts {
        reads.extend(named[*part].reads.iter().cloned());
    }
    let header = header(&|name| reads.contains(name));
    // What it is: its own text, and which program each name stands for.
    let mut key = format!("{header}\n{text}\n\u{1}");
    for part in &parts {
        key.push_str(named[*part].program.digest());
        key.push(',');
    }
    let program = match Compiled::get(&key) {
        Some(program) => program,
        None => {
            let programs: Vec<&BarProgram> =
                parts.iter().map(|part| &named[*part].program).collect();
            let program = BarProgram::compile_naming(&header, text, &refs, &programs).ok()?;
            program.frames();
            Compiled::put(key, program)
        }
    };
    Some((program, reads))
}

/// The programs compiled lately, by their source: the runs of a search over values differ in
/// a number or two, so most of the expressions of a run are those of the run before it. A
/// program is what its source says and nothing else, so one kept is the one compiled again.
/// What is kept is at most [`Compiled::CAP`] bytes, the sources and about what the programs
/// hold ([`BarProgram::held_bytes`]): past that, all are let go. (Until 2026-12-08 only the
/// sources were counted, and a program is some 50 to 100 times its source: a sweep of long
/// rules, whose entries are never asked for twice, kept up to 1.1 GB of them.)
struct Compiled {
    programs: std::collections::HashMap<String, BarProgram>,
    bytes: usize,
}

impl Compiled {
    /// The bytes kept at most: the sources and the programs.
    const CAP: usize = 64 << 20;

    fn kept() -> std::sync::MutexGuard<'static, Compiled> {
        static KEPT: std::sync::OnceLock<std::sync::Mutex<Compiled>> = std::sync::OnceLock::new();
        KEPT.get_or_init(|| {
            std::sync::Mutex::new(Compiled {
                programs: std::collections::HashMap::new(),
                bytes: 0,
            })
        })
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn get(source: &str) -> Option<BarProgram> {
        Compiled::kept().programs.get(source).cloned()
    }

    /// Keeps `program` for `source` and gives the program kept: the one already there when
    /// another thread compiled the same source first, so that every run of a search holds the
    /// one program, never two copies of it (a copy put over the first left the runs that had
    /// the first holding another program than the runs after them).
    fn put(source: String, program: BarProgram) -> BarProgram {
        Compiled::kept().insert(source, program)
    }

    /// What `put` does to the store of the process, on any store: the test of the cap runs on
    /// a store of its own, because the one of the process is shared by every test of the run.
    fn insert(&mut self, source: String, program: BarProgram) -> BarProgram {
        if let Some(kept) = self.programs.get(&source) {
            // The same source put again (compiled by two threads at once): the first stays,
            // and is counted once.
            return kept.clone();
        }
        let bytes = source.len() + program.held_bytes();
        if self.bytes + bytes > Compiled::CAP {
            // The map's own room too: a sweep fills it over and over.
            self.programs = std::collections::HashMap::new();
            self.bytes = 0;
        }
        self.programs.insert(source, program.clone());
        self.bytes += bytes;
        program
    }
}

/// Whether `text` reads a field of the input `name` (`d1.close`: the name as a whole word,
/// then a dot).
fn reads_frame(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(word)
            && text[at + name.len()..].trim_start().starts_with('.')
    })
}

/// The longer frames `programs` read, each longer than the frame the bars are of.
pub(crate) fn frames_read<'a>(
    frame: FxFrame,
    programs: impl IntoIterator<Item = &'a BarProgram>,
) -> Result<Vec<FxFrame>, QqlError> {
    let mut read = BTreeSet::new();
    for program in programs {
        read.extend(program.frames().into_iter().map(|f| f.minutes()));
    }
    let frames: Vec<FxFrame> = FxFrame::ALL
        .into_iter()
        .filter(|f| read.contains(&f.minutes()))
        .collect();
    match frames.iter().find(|f| f.minutes() <= frame.minutes()) {
        Some(short) => Err(invalid(format!(
            "`{}` は読めません。式で読めるのは frame（`{}`）より長い足だけです（`{}` の足そのものは m で読みます）",
            short.name(),
            frame.name(),
            frame.name()
        ))),
        None => Ok(frames),
    }
}

/// The bars an expression reads beside those of the run: a longer frame of its pair
/// (`pair` is `None`), or a pair read by name, in the run's frame.
pub(crate) struct Beside {
    pair: Option<&'static str>,
    frame: FxFrame,
    bars: FxBars,
}

/// The bars of the longer frames and of the pairs `programs` read, over everything the view
/// holds and, after it, the live bars of `tails` (as the bars of `span` are read: its pair's
/// own, and those of each pair read by name that has some).
pub(crate) fn upper_bars(
    view: &View,
    span: &Span,
    programs: &[&BarProgram],
    tails: &Tails<'_>,
) -> Result<Vec<Beside>, QqlError> {
    let mut beside: Vec<Beside> = frames_read(span.frame, programs.iter().copied())?
        .into_iter()
        .map(|frame| Beside {
            pair: None,
            frame,
            bars: tails.bars(view, span, (span.pair, frame), (i64::MIN, i64::MAX)),
        })
        .collect();
    let read: BTreeSet<&'static str> = programs.iter().flat_map(|p| p.pairs()).collect();
    beside.extend(
        qrp_data::FX_REAL_PAIRS
            .into_iter()
            .filter(|pair| read.contains(pair))
            .map(|pair| Beside {
                pair: Some(pair),
                frame: span.frame,
                bars: tails.bars(view, span, (pair, span.frame), (i64::MIN, i64::MAX)),
            }),
    );
    Ok(beside)
}

/// The one-minute bars made from the live rates, joined after the view's
/// ([`View::fx_bars_with_tail`]): those of the pair traded, and those of the other pairs the
/// expressions read by name. A pair without any is read as the view holds it. `until` (UTC
/// microseconds): no minute that begins at or after it is read, of any pair, of the view or
/// live (the bars as they were when every pair was known up to there); `None`: all.
#[derive(Clone, Copy, Default)]
pub struct Tails<'a> {
    pub own: &'a [FxBar],
    pub beside: &'a [(&'static str, Vec<FxBar>)],
    pub until: Option<i64>,
}

impl<'a> Tails<'a> {
    /// The bars of `frame` of `pair` that begin in `from..to`, when `span`'s pair is the
    /// one traded ([`View::fx_bars_with_tail_until`]).
    pub(crate) fn bars(
        &self,
        view: &View,
        span: &Span,
        (pair, frame): (&str, FxFrame),
        (from, to): (i64, i64),
    ) -> FxBars {
        let live = qrp_data::FxTail {
            minutes: self.of(span.pair, pair),
            until: self.until.unwrap_or(i64::MAX),
        };
        span.bars(view, (pair, frame), (from, to), live)
    }

    /// The live bars of `pair`, when `own` is the pair traded.
    fn of(&self, own: &str, pair: &str) -> &'a [FxBar] {
        if pair == own {
            return self.own;
        }
        self.beside
            .iter()
            .find(|(p, _)| *p == pair)
            .map_or(&[], |(_, bars)| bars.as_slice())
    }
}

/// The pairs `programs` read by name (`eurusd.close`), in the order of [`qrp_data::FX_REAL_PAIRS`].
pub(crate) fn pairs_read(programs: &[&BarProgram]) -> Vec<&'static str> {
    let read: BTreeSet<&'static str> = programs.iter().flat_map(|p| p.pairs()).collect();
    qrp_data::FX_REAL_PAIRS
        .into_iter()
        .filter(|pair| read.contains(pair))
        .collect()
}

/// Refuses what the expressions of a crypto asset cannot read: the series of the currency
/// market (policy rates, swaps, the CFTC's reports) tell nothing of a crypto asset, and a
/// pair read by name would be read from the crypto bars, which hold none.
fn crypto_reads(span: &Span, programs: &[&BarProgram]) -> Result<(), QqlError> {
    if !matches!(span.source, crate::fx::Source::Crypto { .. }) {
        return Ok(());
    }
    let refused = if programs.iter().any(|program| program.reads_rates()) {
        "政策金利（m.base_rate など）"
    } else if programs.iter().any(|program| program.reads_swaps()) {
        "スワップ（m.swap_buy など）"
    } else if programs.iter().any(|program| program.reads_cot()) {
        "CFTC の建玉（m.base_cot_… など）"
    } else if programs.iter().any(|program| !program.pairs().is_empty()) {
        "ほかの通貨ペアの足（eurusd.close など）"
    } else {
        return Ok(());
    };
    Err(crate::fx::invalid(format!(
        "暗号資産の asset（gmo.crypto）の式は、{refused}をまだ読めません"
    )))
}

/// What the expressions read beside the bars: Japan's calendar, the policy rates when a
/// program reads one (`m.base_rate`; docs/spec/data.md §4.16) and the swaps when one reads
/// one (`m.swap_buy`; §4.18).
pub(crate) fn calendar(
    view: &View,
    span: &Span,
    programs: &[&BarProgram],
) -> Result<JpDays, QqlError> {
    crypto_reads(span, programs)?;
    let mut days = JpDays::of(view);
    if programs.iter().any(|program| program.reads_rates()) {
        let rates = view
            .policy_rates()
            .map_err(|error| QqlError::new("QQL_POLICY_RATES", error.to_string()))?;
        days = days.with_rates(span.pair, rates.clone());
    }
    if programs.iter().any(|program| program.reads_swaps()) {
        let swaps = view
            .fx_swaps()
            .map_err(|error| QqlError::new("QQL_FX_SWAPS", error.to_string()))?;
        days = days.with_swaps(span.pair, swaps.clone());
    }
    if programs.iter().any(|program| program.reads_cot()) {
        let cot = view
            .cot()
            .map_err(|error| QqlError::new("QQL_COT", error.to_string()))?;
        days = days.with_cot(span.pair, cot.clone());
    }
    Ok(days)
}

/// The swaps' dates, for the notes of an answer whose rules read one: per pair of `pairs`,
/// the first and the latest date a row tells of. `None` when no program reads one.
pub(crate) fn swaps_note(view: &View, pairs: &[&str], programs: &[&BarProgram]) -> Option<String> {
    if !programs.iter().any(|program| program.reads_swaps()) {
        return None;
    }
    let span = view
        .fx_swaps()
        .map(|swaps| swaps.span())
        .unwrap_or_default();
    let mut read = pairs.to_vec();
    read.sort_unstable();
    read.dedup();
    let told: Vec<String> = read
        .iter()
        .map(|pair| match span.iter().find(|(p, _, _)| p == pair) {
            Some((_, first, last)) => format!("{pair} は {first}〜{last}"),
            None => format!("{pair} は無し"),
        })
        .collect();
    Some(format!(
        "swap_buy・swap_sell・swap_days は GMOコインが出すスワップ（1万通貨あたり、series/fx_swap.csv）で、足の日本時間の日付の行を、known の日（UTC）から読みます（{}）。行が無い日は分からない値です。swap_days 日分の合計か1日分かは確かめていません。試算の損益には入れていません",
        told.join("、")
    ))
}

/// The dates of the CFTC's reports, for the notes of an answer whose rules read one: per
/// market of the currencies of `pairs`, the first and the latest date a row tells of.
/// `None` when no program reads one.
pub(crate) fn cot_note(view: &View, pairs: &[&str], programs: &[&BarProgram]) -> Option<String> {
    if !programs.iter().any(|program| program.reads_cot()) {
        return None;
    }
    let span = view.cot().map(|cot| cot.span()).unwrap_or_default();
    let unreleased = view.cot().map_or(0, |cot| cot.unreleased().len());
    let mut read: Vec<&str> = pairs
        .iter()
        .filter_map(|pair| pair.split_once('_'))
        .flat_map(|(base, quote)| [base, quote])
        .collect();
    read.sort_unstable();
    read.dedup();
    let told: Vec<String> = read
        .iter()
        .map(|currency| {
            let Some(market) = qrp_data::Cot::market_of(currency) else {
                return format!("{currency} は銘柄なし");
            };
            let name = if market == *currency {
                (*currency).to_owned()
            } else {
                format!("{currency}（{market}）")
            };
            match span.iter().find(|(m, _, _)| *m == market) {
                Some((_, first, last)) => format!("{name} は {first}〜{last}"),
                None => format!("{name} は無し"),
            }
        })
        .collect();
    Some(format!(
        "base_cot_…・quote_cot_… は CFTC の建玉報告（Commitments of Traders、先物だけ、枚数。series/cot.csv。出典 CFTC Commitments of Traders）で、ペアの基準通貨・相手通貨それぞれの先物（米ドルはドル指数 DXY）の、足が始まる日（UTC）までに読めるようになった最も新しい報告を読みます（{}）。報告は、公表日の記録（series/cot_released.csv）にある公表日の翌日（UTC）から読み、公表日の記録が無い基準日の報告は読みません（いま読んでいない基準日は{}個）。…_cot_age は報告の基準日から足の日までの日数、…_cot_prev_… は同じ日までに読めるようになった1つ前の基準日の報告の値。米ドルの値はドル指数の先物 1 銘柄の報告で、ほかの通貨の先物の建玉を足し合わせたものではありません。通貨の先物は「その通貨の買い・売り」で、ペアの向きとは逆のことがあります（USD/JPY の quote は円の先物）。報告が無い・列が言われていない（TFF は 2006-06 から）ときは分からない値です",
        told.join("、"),
        unreleased
    ))
}

/// The policy rates' last dates, for the notes of an answer whose rules read one: per
/// currency of `pairs` that has rows, `USD 2026-11-30`. `None` when no program reads one.
pub(crate) fn rates_note(view: &View, pairs: &[&str], programs: &[&BarProgram]) -> Option<String> {
    if !programs.iter().any(|program| program.reads_rates()) {
        return None;
    }
    let through = view
        .policy_rates()
        .map(|rates| rates.through())
        .unwrap_or_default();
    let mut read: Vec<&str> = pairs
        .iter()
        .filter_map(|pair| qrp_data::fx_pair_currencies(pair))
        .flat_map(|(base, quote)| [base, quote])
        .collect();
    read.sort_unstable();
    read.dedup();
    let told: Vec<String> = read
        .iter()
        .map(
            |currency| match through.iter().find(|(c, _)| c == currency) {
                Some((_, date)) => format!("{currency} は {date} まで"),
                None => format!("{currency} は無し"),
            },
        )
        .collect();
    Some(format!(
        "base_rate・quote_rate は中央銀行の政策金利（年率%、series/policy_rate.csv。出典 BIS, Central bank policy rates）で、各行は known の日（UTC）から読みます。最後の行より後は最後の値のままです（{}）。行が無い期間・政策金利の無い期間は分からない値です",
        told.join("、")
    ))
}

/// The columns of `programs` over `bars` (of `span`'s frame), a longer frame or a pair read
/// at its last bar that has ended.
pub(crate) fn evaluate(
    view: &View,
    span: &Span,
    bars: FxBarsRef<'_>,
    upper: &[Beside],
    programs: &[&BarProgram],
) -> Result<Vec<BarColumn>, QqlError> {
    let upper: Vec<FrameBars<'_>> = upper
        .iter()
        .map(|beside| FrameBars {
            pair: beside.pair,
            frame: beside.frame,
            bars: beside.bars.as_ref(),
        })
        .collect();
    evaluate_frames(
        programs,
        FrameBars {
            pair: None,
            frame: span.frame,
            bars,
        },
        &upper,
        &calendar(view, span, programs)?,
    )
    .map_err(QqlError::from_eval)
}

/// [`evaluate`], but only the bars from bar `from` on are given, the same cells bit for bit
/// (`qrp_dsl::evaluate_frames_from`). With `carried`, the functions since a start go on from
/// the states the judgement before kept there (`qrp_dsl::evaluate_frames_carried`).
pub(crate) fn evaluate_from(
    view: &View,
    span: &Span,
    bars: FxBarsRef<'_>,
    upper: &[Beside],
    programs: &[&BarProgram],
    from: usize,
    carried: Option<&mut qrp_dsl::Carried>,
) -> Result<Vec<BarColumn>, QqlError> {
    let upper: Vec<FrameBars<'_>> = upper
        .iter()
        .map(|beside| FrameBars {
            pair: beside.pair,
            frame: beside.frame,
            bars: beside.bars.as_ref(),
        })
        .collect();
    let primary = FrameBars {
        pair: None,
        frame: span.frame,
        bars,
    };
    let calendar = calendar(view, span, programs)?;
    match carried {
        Some(carried) => {
            qrp_dsl::evaluate_frames_carried(programs, primary, &upper, &calendar, from, carried)
        }
        None => qrp_dsl::evaluate_frames_from(programs, primary, &upper, &calendar, from),
    }
    .map_err(QqlError::from_eval)
}

/// The bars [`evaluate_in_chunks`] tells the cells of at a time: the columns it works with
/// are this long (and the bars the expressions read back), whatever the bars are. Measured
/// 2026-12-17 (docs/spec/verification.md §3.5.1): shorter chunks take less time (the
/// columns stay in the cache) down to about this many, and less memory. The cells are the
/// same whatever the chunk; which length takes the least time is the machine's to tell
/// (docs/spec/qql.md §2.11c: 16,384 took less memory and, on one machine, more time).
pub(crate) const CHUNK_BARS: usize = 1 << 16;

thread_local! {
    /// The chunk of this thread's runs, in place of [`CHUNK_BARS`] ([`with_chunk_bars`]).
    static CHUNK_BARS_HERE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with chunks of `bars` bars in the runs of this thread, in place of
/// [`CHUNK_BARS`]: the results are the same whatever the chunk (a test runs few bars in
/// short chunks to tell so, a measurement tries lengths). The chunk before is back when `f`
/// returns.
pub fn with_chunk_bars<T>(bars: usize, f: impl FnOnce() -> T) -> T {
    struct Back(Option<usize>);
    impl Drop for Back {
        fn drop(&mut self) {
            CHUNK_BARS_HERE.set(self.0);
        }
    }
    let _back = Back(CHUNK_BARS_HERE.replace(Some(bars)));
    f()
}

pub(crate) fn chunk_bars() -> usize {
    CHUNK_BARS_HERE.get().unwrap_or(CHUNK_BARS)
}

/// [`evaluate`] of expressions that read only the last bars ([`qrp_dsl::bars_read_back`]),
/// `chunk` bars at a time: the same cells, bit for bit, while the columns worked with are a
/// chunk long instead of as long as the bars. Each chunk is worked out over its bars and
/// those the expressions read back before it, where they are. `None` when the cells cannot be
/// told that way (the expressions read more than the last bars, or a function of the last
/// bars met an unknown input): [`evaluate`] tells them then.
pub(crate) fn evaluate_in_chunks(
    view: &View,
    span: &Span,
    bars: FxBarsRef<'_>,
    programs: &[&BarProgram],
    chunk: usize,
) -> Result<Option<Vec<BarColumn>>, QqlError> {
    let Some(back) = qrp_dsl::bars_read_back(programs) else {
        return Ok(None);
    };
    let calendar = calendar(view, span, programs)?;
    let n = bars.len();
    let mut columns: Vec<BarColumn> = programs
        .iter()
        .map(|_| BarColumn {
            values: Vec::with_capacity(n),
            reasons: Vec::with_capacity(n),
        })
        .collect();
    // The chunks' columns are written into the same memory one chunk after another.
    let kept = kept_bytes(chunk.max(1).saturating_add(back + 1).min(n), programs.len());
    qrp_dsl::with_buffers_kept(kept, || {
        let mut from = 0;
        while from < n {
            let to = (from + chunk.max(1)).min(n);
            let Some(cells) = evaluate_chunk(&calendar, span, bars, programs, back, from..to)?
            else {
                return Ok(None);
            };
            for (column, cells) in columns.iter_mut().zip(&cells) {
                column.values.extend_from_slice(&cells.values);
                column.reasons.extend_from_slice(&cells.reasons);
            }
            qrp_dsl::give_back(cells);
            from = to;
        }
        Ok(Some(columns))
    })
}

/// [`evaluate_window`] for rules that are all a cross of two means, left as the signs of the pairs of means
/// ([`qrp_dsl::PackedSet`]), or `None` when the cells are not told on the road of integers (the caller then
/// asks [`evaluate_window`]).
pub(crate) fn evaluate_window_packed(
    calendar: &JpDays,
    span: &Span,
    (bars, first): (FxBarsRef<'_>, usize),
    programs: &[&BarProgram],
    from: usize,
) -> Result<Option<qrp_dsl::PackedSet>, QqlError> {
    let primary = FrameBars {
        pair: None,
        frame: span.frame,
        bars,
    };
    if first == 0 {
        qrp_dsl::evaluate_frames_from_packed(programs, primary, calendar, from)
    } else {
        qrp_dsl::with_bars_origin(first, || {
            qrp_dsl::evaluate_frames_window_packed(programs, primary, calendar, from - first)
        })
    }
    .map_err(QqlError::from_eval)
}

/// The most bytes of buffers kept between the evaluations of chunks `wide` bars long of
/// `programs` expressions ([`qrp_dsl::with_buffers_kept`]): twice the columns of the
/// expressions and the columns worked with, which is more than one evaluation holds at a
/// time.
pub(crate) fn kept_bytes(wide: usize, programs: usize) -> usize {
    wide.saturating_mul(CELL_BYTES * 2 * (programs + TRANSIENT_COLUMNS))
}

/// The cells of the bars `of` of `bars` (a column's first cell is bar `of.start`'s), worked
/// out over those bars and the `back` bars the expressions read before them
/// ([`qrp_dsl::bars_read_back`]) alone. `None` as [`qrp_dsl::evaluate_frames_window`].
pub(crate) fn evaluate_chunk(
    calendar: &JpDays,
    span: &Span,
    bars: FxBarsRef<'_>,
    programs: &[&BarProgram],
    back: usize,
    of: std::ops::Range<usize>,
) -> Result<Option<Vec<BarColumn>>, QqlError> {
    // One bar more than is read back: the cells are told from a bar after the first.
    let first = of.start.saturating_sub(back + 1);
    evaluate_window(
        calendar,
        span,
        (bars.slice(first..of.end), first),
        programs,
        of.start,
    )
}

/// [`evaluate_chunk`] of bars at hand alone: `bars`, the first of them the series' bar
/// `first`, are the bars of the chunk and those read back before it; the cells are of the
/// bars from the series' bar `from` on.
pub(crate) fn evaluate_window(
    calendar: &JpDays,
    span: &Span,
    (bars, first): (FxBarsRef<'_>, usize),
    programs: &[&BarProgram],
    from: usize,
) -> Result<Option<Vec<BarColumn>>, QqlError> {
    let primary = FrameBars {
        pair: None,
        frame: span.frame,
        bars,
    };
    if first == 0 {
        // The window begins at the series' first bar: its cells are the series'.
        qrp_dsl::evaluate_frames_from(programs, primary, &[], calendar, from).map(Some)
    } else {
        // The bars given begin at the series' bar `first`: a window summed as a running
        // total is told by its place in the series (`qrp_dsl::with_running_sums`).
        qrp_dsl::with_bars_origin(first, || {
            qrp_dsl::evaluate_frames_window(programs, primary, calendar, from - first)
        })
    }
    .map_err(QqlError::from_eval)
}

/// What the bars read beside those of the run hold by the estimate: the bars, and a column
/// of each while it is brought to the bars of the run.
pub(crate) fn upper_bytes(upper: &[Beside]) -> usize {
    upper
        .iter()
        .map(|beside| beside.bars.len() * (BAR_BYTES + CELL_BYTES * TRANSIENT_COLUMNS))
        .sum()
}

pub(crate) fn name_refusal(kind: &str, name: &str) -> Option<QqlError> {
    (!valid_name(name) || RESERVED.contains(&name)).then(|| {
        invalid(format!(
            "{kind} の名前 `{name}` は使えません（英字か _ で始まる英数字と _。{} は使えません）",
            RESERVED.join("、")
        ))
    })
}

/// Checks an `fx_search` query and gives its canonical form (every default written out) and id.
pub fn compile(query: &Value) -> Result<FxSearch, QqlError> {
    let Value::Object(object) = query else {
        return Err(invalid("query はオブジェクトです"));
    };
    only_keys(
        object,
        &[
            "kind",
            "asset",
            "frame",
            "from",
            "to",
            "day_start",
            "spread_pips",
            "spread_bps",
            "let",
            "where",
            "measure",
            "group_by",
            "agg",
            "limit",
            "order",
        ],
        "fx_search",
    )?;
    let span = span(object)?;
    let (limit, newest_first) = limit_order(object)?;
    let field = |key: &str| object.get(key).unwrap_or(&Value::Null);
    let lets = strings(field("let"), "let")?;
    let measure_texts = strings(field("measure"), "measure")?;
    let group_by = list(field("group_by"), "group_by")?;
    let agg_texts = strings(field("agg"), "agg")?;
    let filter_text = match field("where") {
        Value::Null => None,
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        _ => return Err(invalid("where は条件の式（文字列）です")),
    };
    for name in lets.keys() {
        if let Some(refusal) = name_refusal("let", name) {
            return Err(refusal);
        }
    }
    let mut measures = Vec::new();
    for (name, text) in &measure_texts {
        if let Some(refusal) = name_refusal("measure", name) {
            return Err(refusal);
        }
        if lets.contains_key(name) {
            return Err(invalid(format!(
                "`{name}` が let と measure の両方にあります"
            )));
        }
        measures.push((name.clone(), measure(name, text)?));
    }
    // Nothing a row is chosen or grouped by may read what comes after the bar.
    for (name, text) in &lets {
        reject_lookahead(text, &format!("let `{name}`"), &measure_texts)?;
    }
    if let Some(text) = &filter_text {
        reject_lookahead(text, "where", &measure_texts)?;
    }
    for text in &group_by {
        reject_lookahead(text, &format!("group_by `{text}`"), &measure_texts)?;
    }
    let expanded = Lets::of(&lets)?;
    let mut programs = Vec::new();
    let mut columns = Vec::new();
    for name in lets.keys() {
        let (program, condition) = expanded.program(&format!("let `{name}`"), name, None)?;
        programs.push(program);
        columns.push((name.clone(), condition));
    }
    let filter = match &filter_text {
        Some(text) => {
            programs.push(expanded.program("where", text, Some(true))?.0);
            Some(programs.len() - 1)
        }
        None => None,
    };
    let mut keys = Vec::new();
    for text in &group_by {
        let place = format!("group_by `{text}`");
        let key = match key(text)? {
            KeySpec::Plain(key) => key,
            KeySpec::Value(x) => {
                programs.push(expanded.program(&place, &x, Some(false))?.0);
                Key::Value(programs.len() - 1)
            }
            KeySpec::Regime(c) => {
                programs.push(expanded.program(&place, &c, Some(true))?.0);
                Key::Regime(programs.len() - 1)
            }
        };
        if keys.iter().any(|(name, _)| name == text) {
            return Err(QqlError::new(
                "QQL_INVALID_GROUP_BY",
                format!("group_by に `{text}` が2回あります"),
            ));
        }
        keys.push((text.clone(), key));
    }
    let resolve = |name: &str| {
        columns
            .iter()
            .position(|(n, _)| n == name)
            .map(|at| (at, columns[at].1))
            .or_else(|| {
                measures
                    .iter()
                    .position(|(n, _)| n == name)
                    .map(|at| (columns.len() + at, false))
            })
    };
    let mut aggs = Vec::new();
    for (name, text) in &agg_texts {
        let agg = parse_agg(text, &resolve).map_err(|error| {
            crate::expr::naming_columns(
                error,
                columns
                    .iter()
                    .map(|(n, _)| n.as_str())
                    .chain(measures.iter().map(|(n, _)| n.as_str())),
            )
        })?;
        if matches!(
            agg,
            Agg::Daily(_) | Agg::TNonoverlap(..) | Agg::Matched(..) | Agg::Pool(_)
        ) {
            return Err(QqlError::new(
                "QQL_INVALID_EXPRESSION",
                format!(
                    "agg `{text}`: fx_search で使える集計は count, days, known, mean, win, median, quantile, std, sum, sumsq, min, max です"
                ),
            ));
        }
        aggs.push((name.clone(), agg));
    }
    if aggs.is_empty() && !keys.is_empty() {
        return Err(invalid("group_by には agg が要ります"));
    }
    if aggs.is_empty() && !measures.is_empty() {
        return Err(QqlError::new(
            "QQL_LOOKAHEAD",
            "measure の列（足より後の値）は agg だけで使えます。agg を書いてください",
        ));
    }
    let mut canonical = json!({
        "kind": "fx_search",
        "asset": span.asset(),
        "frame": span.frame.name(),
        "from": jst_text(span.from),
        "to": jst_text(span.to),
        "day_start": span.day_start_text(),
        "let": lets,
        "where": filter_text,
        "measure": measure_texts,
        "group_by": group_by,
        "agg": agg_texts,
        "limit": limit,
        "order": if newest_first { "desc" } else { "asc" },
    });
    span.canonical_into(&mut canonical);
    frames_read(span.frame, &programs)?;
    Ok(FxSearch {
        id: crate::query::hex(&Sha256::digest(canonical.to_string().as_bytes())),
        canonical,
        span,
        programs,
        lets: columns,
        filter,
        measures,
        keys,
        aggs,
        limit,
        newest_first,
    })
}

/// `out[j]` is the highest (`highest`) or lowest of `x[j..j + h]`; unknown where the window
/// runs past the end.
fn window_extreme(x: &[f64], h: usize, highest: bool) -> Vec<f64> {
    let mut out = vec![f64::NAN; x.len()];
    let mut queue: VecDeque<usize> = VecDeque::new();
    for (r, &value) in x.iter().enumerate() {
        while queue.back().is_some_and(|&b| {
            if highest {
                x[b] <= value
            } else {
                x[b] >= value
            }
        }) {
            queue.pop_back();
        }
        queue.push_back(r);
        if r + 1 >= h {
            let j = r + 1 - h;
            while queue.front().is_some_and(|&f| f < j) {
                queue.pop_front();
            }
            out[j] = x[queue[0]];
        }
    }
    out
}

/// A measure's value at every bar (unknown where the bars after it are not all there).
fn measure_column(bars: &FxBars, measure: Measure) -> Vec<f64> {
    let n = bars.len();
    let mid = |value: usize| -> Vec<f64> { (0..n).map(|i| bars.middle(value, i)).collect() };
    let h = measure.horizon();
    let mut out = vec![f64::NAN; n];
    match measure {
        Measure::Return(_, side) => {
            for (i, cell) in out.iter_mut().enumerate().take(n.saturating_sub(h)) {
                let (enter, leave) = (i + 1, i + h);
                *cell = match side {
                    Side::Mid => {
                        (bars.bid[3][leave] + bars.ask[3][leave])
                            / (bars.bid[0][enter] + bars.ask[0][enter])
                            - 1.0
                    }
                    Side::Long => bars.bid[3][leave] / bars.ask[0][enter] - 1.0,
                    Side::Short => 1.0 - bars.ask[3][leave] / bars.bid[0][enter],
                };
            }
        }
        Measure::Max(_) | Measure::Min(_) => {
            let highest = matches!(measure, Measure::Max(_));
            let extreme = window_extreme(&mid(if highest { 1 } else { 2 }), h, highest);
            let open = mid(0);
            for (i, cell) in out.iter_mut().enumerate().take(n.saturating_sub(h)) {
                *cell = extreme[i + 1] / open[i + 1] - 1.0;
            }
        }
    }
    for cell in &mut out {
        if !cell.is_finite() {
            *cell = f64::NAN;
        }
    }
    out
}

/// What one aggregation keeps of one group.
struct Acc {
    n: u64,
    mean: f64,
    m2: f64,
    sum: f64,
    sumsq: f64,
    min: f64,
    max: f64,
    wins: u64,
    /// The known values, for a median or a quantile.
    values: Option<Vec<f64>>,
}

impl Acc {
    fn new(agg: &Agg) -> Acc {
        Acc {
            n: 0,
            mean: 0.0,
            m2: 0.0,
            sum: 0.0,
            sumsq: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            wins: 0,
            values: matches!(agg, Agg::Median(_) | Agg::Quantile(..)).then(Vec::new),
        }
    }

    fn add(&mut self, v: f64) {
        if !v.is_finite() {
            return;
        }
        self.n += 1;
        let delta = v - self.mean;
        self.mean += delta / self.n as f64;
        self.m2 += delta * (v - self.mean);
        self.sum += v;
        self.sumsq += v * v;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.wins += u64::from(v > 0.0);
        if let Some(values) = &mut self.values {
            values.push(v);
        }
    }
}

struct Group {
    rows: u64,
    days: u64,
    last_day: i32,
    accs: Vec<Acc>,
}

/// Runs an `fx_search` over `view`.
pub fn run(view: &View, query: &FxSearch) -> Result<Value, QqlError> {
    let span = &query.span;
    // Every bar the view holds: an expression's value at a bar is the same whatever period
    // is asked for.
    span.check(view)?;
    let bars = Tails::default().bars(view, span, (span.pair, span.frame), (i64::MIN, i64::MAX));
    let n = bars.len();
    let mut read = BTreeSet::new();
    for (_, agg) in &query.aggs {
        agg.columns(&mut read);
    }
    let used: Vec<usize> = (0..query.measures.len())
        .filter(|m| read.contains(&(query.lets.len() + m)))
        .collect();
    let programs: Vec<&BarProgram> = query.programs.iter().collect();
    let upper = upper_bars(view, span, &programs, &Tails::default())?;
    let lo = bars.open_times.partition_point(|t| *t < span.from);
    let hi = bars.open_times.partition_point(|t| *t < span.to);
    // The bars and the measures' columns are held whole (a measure reads the bars after the
    // period, an expression those before it); a column of an expression is held from the
    // period's first bar on only, the same cells as the whole column's ([`evaluate_from`]).
    let held_bytes = n * (BAR_BYTES + CELL_BYTES * TRANSIENT_COLUMNS + 8 * used.len())
        + (n - lo) * CELL_BYTES * query.programs.len()
        + upper_bytes(&upper);
    if held_bytes > HELD_BYTES {
        return Err(QqlError::new(
            "QQL_TOO_LARGE",
            format!(
                "{n}本の足と、期間の最初から後ろの{}本ぶんの式の列・測る側の列を持つと約{}MBの見込みで、上限の{}MBを超えます。from を後ろへ寄せるか、let・measure を減らすか、長い足にしてください",
                n - lo,
                held_bytes / 1_000_000,
                HELD_BYTES / 1_000_000
            ),
        ));
    }
    let columns: Vec<BarColumn> =
        evaluate_from(view, span, bars.as_ref(), &upper, &programs, lo, None)?;
    drop(upper);
    let mut unknown = 0u64;
    let passed: Vec<usize> = (lo..hi)
        .filter(|&i| match query.filter {
            None => true,
            Some(f) => {
                let v = columns[f].values[i - lo];
                unknown += u64::from(v.is_nan());
                v == 1.0
            }
        })
        .collect();
    let horizon = query
        .measures
        .iter()
        .map(|(_, m)| m.horizon())
        .max()
        .unwrap_or(0);
    let mut result = Map::new();
    let (names, rows, total_groups): (Vec<String>, Vec<Value>, Option<usize>) = if query
        .aggs
        .is_empty()
    {
        let shown: Vec<usize> = if query.newest_first {
            passed.iter().rev().take(query.limit).copied().collect()
        } else {
            passed.iter().take(query.limit).copied().collect()
        };
        let rows = shown
            .iter()
            .map(|&i| {
                let mut row = vec![json!(jst_text(bars.open_times[i]))];
                row.extend(query.lets.iter().enumerate().map(|(c, (_, condition))| {
                    let v = columns[c].values[i - lo];
                    if *condition && v.is_finite() {
                        json!(v == 1.0)
                    } else {
                        number(v)
                    }
                }));
                Value::Array(row)
            })
            .collect();
        let names = std::iter::once("t".to_owned())
            .chain(query.lets.iter().map(|(name, _)| name.clone()))
            .collect();
        (names, rows, None)
    } else {
        let mut measured: Vec<Option<Vec<f64>>> = vec![None; query.measures.len()];
        for &m in &used {
            measured[m] = Some(measure_column(&bars, query.measures[m].1));
        }
        let cell = |i: usize| {
            let (columns, measured, lets) = (&columns, &measured, query.lets.len());
            move |c: usize| {
                if c < lets {
                    columns[c].values[i - lo]
                } else {
                    measured[c - lets].as_ref().map_or(f64::NAN, |m| m[i])
                }
            }
        };
        let mut groups: BTreeMap<Vec<Option<i64>>, Group> = BTreeMap::new();
        for &i in &passed {
            let clock = fx_clock(bars.open_times[i]);
            let (year, month, _) = Date(clock.day).ymd();
            let key: Vec<Option<i64>> = query
                .keys
                .iter()
                .map(|(_, key)| match *key {
                    Key::Year => Some(i64::from(year)),
                    Key::Month => Some(i64::from(year) * 100 + i64::from(month)),
                    Key::Date => Some(i64::from(clock.day)),
                    Key::Weekday => Some(i64::from(clock.weekday)),
                    Key::Hour => Some(i64::from(clock.minute_of_day / 60)),
                    Key::Value(p) => {
                        let v = columns[p].values[i - lo];
                        (v.is_finite() && v.fract() == 0.0 && v.abs() < 9e15).then_some(v as i64)
                    }
                    Key::Regime(p) => {
                        let v = columns[p].values[i - lo];
                        v.is_finite().then_some(i64::from(v == 1.0))
                    }
                })
                .collect();
            if !groups.contains_key(&key) && groups.len() == MAX_GROUPS {
                return Err(QqlError::new(
                    "QQL_TOO_MANY_GROUPS",
                    format!("グループが{MAX_GROUPS}を超えます。group_by を粗くしてください"),
                ));
            }
            let group = groups.entry(key).or_insert_with(|| Group {
                rows: 0,
                days: 0,
                last_day: i32::MIN,
                accs: query.aggs.iter().map(|(_, agg)| Acc::new(agg)).collect(),
            });
            group.rows += 1;
            // The rows come in time order, so a group's days come in order too.
            if group.last_day != clock.day {
                group.last_day = clock.day;
                group.days += 1;
            }
            let at = cell(i);
            for ((_, agg), acc) in query.aggs.iter().zip(&mut group.accs) {
                match agg {
                    Agg::Mean(x)
                    | Agg::Win(x)
                    | Agg::Known(x)
                    | Agg::Median(x)
                    | Agg::Quantile(x, _)
                    | Agg::Std(x)
                    | Agg::Sum(x)
                    | Agg::SumSq(x)
                    | Agg::Min(x)
                    | Agg::Max(x) => acc.add(x.eval(&at)),
                    _ => {}
                }
            }
        }
        let total = groups.len();
        let ordered: Vec<(Vec<Option<i64>>, Group)> = if query.newest_first {
            groups.into_iter().rev().take(query.limit).collect()
        } else {
            groups.into_iter().take(query.limit).collect()
        };
        let rows = ordered
            .into_iter()
            .map(|(key, mut group)| {
                let mut row: Vec<Value> = query
                    .keys
                    .iter()
                    .zip(&key)
                    .map(|((_, kind), value)| match (kind, value) {
                        (_, None) => Value::Null,
                        (Key::Month, Some(v)) => json!(format!("{:04}-{:02}", v / 100, v % 100)),
                        (Key::Date, Some(v)) => json!(Date(*v as i32).to_string()),
                        (Key::Regime(_), Some(v)) => json!(*v == 1),
                        (_, Some(v)) => json!(v),
                    })
                    .collect();
                for ((_, agg), acc) in query.aggs.iter().zip(&mut group.accs) {
                    let n = acc.n as f64;
                    row.push(match agg {
                        Agg::Count => json!(group.rows),
                        Agg::Days => json!(group.days),
                        Agg::Known(_) => json!(acc.n),
                        _ if acc.n == 0 => Value::Null,
                        Agg::Mean(_) => number(acc.mean),
                        Agg::Win(_) => number(acc.wins as f64 / n),
                        Agg::Std(_) if acc.n > 1 => number((acc.m2 / (n - 1.0)).sqrt()),
                        Agg::Std(_) => Value::Null,
                        Agg::Sum(_) => number(acc.sum),
                        Agg::SumSq(_) => number(acc.sumsq),
                        Agg::Min(_) => number(acc.min),
                        Agg::Max(_) => number(acc.max),
                        Agg::Median(_) | Agg::Quantile(..) => {
                            let values = acc.values.as_mut().expect("the values of a quantile");
                            values.sort_unstable_by(f64::total_cmp);
                            let q = if let Agg::Quantile(_, q) = agg {
                                *q
                            } else {
                                0.5
                            };
                            number(quantile(values, q))
                        }
                        _ => Value::Null,
                    });
                }
                Value::Array(row)
            })
            .collect();
        let names = query
            .keys
            .iter()
            .map(|(name, _)| name.clone())
            .chain(query.aggs.iter().map(|(name, _)| name.clone()))
            .collect();
        (names, rows, Some(total))
    };
    let shown = rows.len();
    result.insert("kind".into(), json!("fx_search"));
    result.insert("asset".into(), json!(span.asset()));
    result.insert("pair".into(), json!(span.pair));
    result.insert("frame".into(), json!(span.frame.name()));
    result.insert("columns".into(), json!(names));
    result.insert("rows".into(), Value::Array(rows));
    result.insert("total_rows".into(), json!(passed.len()));
    result.insert("total_groups".into(), json!(total_groups));
    result.insert(
        "truncated".into(),
        json!(total_groups.unwrap_or(passed.len()) > shown),
    );
    result.insert(
        "pip_size".into(),
        json!(crate::fx::pip_of(span.source, span.pair)),
    );
    result.insert("bars_in_period".into(), json!(hi - lo));
    result.insert("unknown_rows".into(), json!(unknown));
    result.insert("bars_evaluated".into(), json!(n));
    result.insert("horizon".into(), json!(horizon));
    result.insert("held_mb".into(), json!(held_bytes / 1_000_000));
    result.insert("held_limit_mb".into(), json!(HELD_BYTES / 1_000_000));
    result.insert(
        "held".into(),
        held(view, span.source, span.pair, span.day_start),
    );
    result.insert(
        "notes".into(),
        json!([
            "式は保存されている足のすべてで計算し、行は期間の足のうち where が真のもの（where の値が分からない足は unknown_rows に数えて、行にしません）",
            "date・time は足の始まり（日本時間）。足は1分足から読むときに作り、1分足が1本もない足はありません",
            "measure は次の足の始値で入り、h 本あとの足の終値で出たときの値。fwd_return(h) は BID と ASK の平均どうし（費用なし）、long は ASK で買って BID で売る、short は BID で売って ASK で買い戻す。h は実在する足で数え、週末などの空きはまたぎます",
            "weekday は 1（月）〜7（日）。祝日は見ていません",
        ]),
    );
    if let (Some(note), Some(Value::Array(notes))) =
        (crate::fx::source_note(span.source), result.get_mut("notes"))
    {
        notes.push(json!(note));
    }
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is kept is counted by what the programs hold, not by their sources alone, and
    /// stays under the cap however many are put.
    #[test]
    fn the_programs_kept_are_counted_by_what_they_hold_and_stay_under_the_cap() {
        let text = "rolling_mean(m.close, 7) > rolling_max(m.high, 20) & m.close > m.open";
        let (program, _) = program("where", text, Some(true)).unwrap();
        let held = program.held_bytes();
        assert!(
            held > 4 * text.len(),
            "{held} bytes for {} of text",
            text.len()
        );
        let puts = 2 * Compiled::CAP / held;
        // A store of its own: the one of the process is shared by every test that compiles
        // (旧Issue 1569), and what it holds beside this test's programs changes the count.
        let mut kept = Compiled {
            programs: std::collections::HashMap::new(),
            bytes: 0,
        };
        let mut let_go = false;
        let mut before = 0;
        for at in 0..puts {
            kept.insert(format!("made-up {at}"), program.clone());
            assert!(kept.bytes <= Compiled::CAP, "{} bytes", kept.bytes);
            assert!(kept.bytes >= kept.programs.len() * held);
            let_go |= kept.programs.len() < before;
            before = kept.programs.len();
        }
        assert!(let_go, "{puts} puts never passed the cap");
    }

    /// Two copies of one source compiled at the same time (by two threads) are not both kept:
    /// the first put stays and is what both are given, so the runs of a search that compiled
    /// it at once still hold one program (a flaky test of `fx_trial_vary` was this, 旧Issue 1868).
    #[test]
    fn a_source_put_again_keeps_the_first_program_and_is_counted_once() {
        let source = format!("{}\nm.close > m.open", header(&|_| false));
        let compile = || BarProgram::compile(&source, &[]).unwrap();
        let (first, second) = (compile(), compile());
        assert!(
            !first.is_shared_with(&second),
            "two compilations are two programs"
        );
        let mut kept = Compiled {
            programs: std::collections::HashMap::new(),
            bytes: 0,
        };
        let given_first = kept.insert(source.clone(), first.clone());
        let bytes = kept.bytes;
        let given_second = kept.insert(source.clone(), second.clone());
        assert!(given_first.is_shared_with(&first));
        assert!(
            given_second.is_shared_with(&first),
            "the second put is given the first program"
        );
        assert!(!given_second.is_shared_with(&second));
        assert_eq!((kept.programs.len(), kept.bytes), (1, bytes));
    }

    /// A program compiled before is the program compiled again; what is wrong is told with
    /// the place asked from, every time.
    #[test]
    fn a_source_compiled_before_is_the_same_program_and_a_wrong_one_is_refused_each_time() {
        let text = "rolling_mean(m.close, 7) > d1.close & eurusd.close > 1";
        let (first, condition) = program("where", text, Some(true)).unwrap();
        let (again, _) = program("let `a`", text, None).unwrap();
        assert!(condition);
        assert_eq!(first.digest(), again.digest());
        assert_eq!(first.canonical(), again.canonical());
        assert_eq!(first.frames(), again.frames());
        assert_eq!(first.frames(), vec![FxFrame::D1]);
        assert_eq!(again.pairs(), vec!["EUR_USD"]);
        // A branch a constant condition never takes is not read.
        let (taken, _) = program("where", "if(1 > 0, m.close, d1.close) > 0", None).unwrap();
        assert!(taken.frames().is_empty());
        for place in ["where", "let `a`"] {
            let refused = program(place, text, Some(false)).unwrap_err();
            assert!(refused.message.starts_with(place), "{}", refused.message);
            let refused = program(place, "rolling_mean(m.close, 0)", None).unwrap_err();
            assert!(refused.message.starts_with(place), "{}", refused.message);
        }
    }

    /// The cells of every expression of `texts` (the `let`s themselves too) read with the
    /// `let`s taken by name, against the cells of the same text written out, over made-up
    /// one-minute bars of two pairs. How many expressions were compared.
    fn cells_by_name_are_those_written_out(
        lets: &BTreeMap<String, String>,
        texts: &[String],
    ) -> usize {
        use qrp_data::{DataPlane, FX_MINUTE_MICROS, FxBar};
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let first = (19_800 * 1440 + 21 * 60) * FX_MINUTE_MICROS;
        let mut ingest = plane.ingest().unwrap();
        for (pair, base, wave) in [("USD_JPY", 150.0, 97.0), ("EUR_USD", 1.08, 61.0)] {
            let level = |m: i64| {
                base * (1.0 + (m as f64 / wave).sin() * 0.004 + (m as f64 / 1900.0).sin() * 0.02)
            };
            let bars: Vec<FxBar> = (0..60_000)
                .map(|m| {
                    let (open, close) = (level(m), level(m + 1));
                    let (high, low) = (open.max(close) * 1.00002, open.min(close) * 0.99998);
                    let ask = 1.00003;
                    FxBar {
                        open_time: first + m * FX_MINUTE_MICROS,
                        bid: [open, high, low, close],
                        ask: [open * ask, high * ask, low * ask, close * ask],
                    }
                })
                .collect();
            ingest.add_fx_bars(pair, &bars).unwrap();
        }
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        let named = Lets::of(lets).unwrap();
        assert!(named.named.is_some(), "the lets are not taken by name");
        let mut compared = 0;
        for frame in [FxFrame::M15, FxFrame::H1] {
            let span = Span {
                source: crate::fx::Source::Gmo,
                pair: "USD_JPY",
                frame,
                from: i64::MIN,
                to: i64::MAX,
                day_start: 21 * 60 * FX_MINUTE_MICROS,
                day_start_jst: 6 * 60,
            };
            let bars =
                Tails::default().bars(&view, &span, ("USD_JPY", frame), (i64::MIN, i64::MAX));
            for text in lets.keys().chain(texts) {
                let written = crate::expr::substitute(text, &named.expanded);
                let Ok((written, _)) = program("where", &written, None) else {
                    continue;
                };
                let (by_name, _) = named.program("where", text, None).unwrap();
                assert_eq!(written.canonical(), by_name.canonical(), "{text}");
                let cells = |program: &BarProgram| {
                    let upper = upper_bars(&view, &span, &[program], &Tails::default()).unwrap();
                    evaluate(&view, &span, bars.as_ref(), &upper, &[program])
                        .unwrap()
                        .pop()
                        .unwrap()
                };
                let (written, by_name) = (cells(&written), cells(&by_name));
                assert_eq!(written.reasons, by_name.reasons, "{text}");
                let bits = |column: &BarColumn| -> Vec<u64> {
                    column.values.iter().map(|v| v.to_bits()).collect()
                };
                assert_eq!(bits(&written), bits(&by_name), "{text}");
                compared += 1;
            }
        }
        compared
    }

    /// Expressions that read only the last bars are worked out a chunk of bars at a time to
    /// the cells of every bar at once, bit for bit; what reads more is not told in chunks.
    #[test]
    fn the_cells_worked_out_in_chunks_are_those_worked_out_at_once() {
        use qrp_data::{DataPlane, FX_MINUTE_MICROS, FxBar};
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let first = (19_800 * 1440 + 21 * 60) * FX_MINUTE_MICROS;
        let level = |m: i64| 150.0 + (m as f64 / 97.0).sin() * 0.6 + (m as f64 / 13.0).cos() * 0.05;
        let bars: Vec<FxBar> = (0..3_000)
            .map(|m| {
                let (open, close) = (level(m), level(m + 1));
                let (high, low) = (open.max(close) + 0.003, open.min(close) - 0.003);
                FxBar {
                    open_time: first + m * FX_MINUTE_MICROS,
                    bid: [open, high, low, close],
                    ask: [open + 0.004, high + 0.004, low + 0.004, close + 0.004],
                }
            })
            .collect();
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        let span = Span {
            source: crate::fx::Source::Gmo,
            pair: "USD_JPY",
            frame: FxFrame::M1,
            from: i64::MIN,
            to: i64::MAX,
            day_start: 21 * 60 * FX_MINUTE_MICROS,
            day_start_jst: 6 * 60,
        };
        let bars =
            Tails::default().bars(&view, &span, ("USD_JPY", FxFrame::M1), (i64::MIN, i64::MAX));
        let of = |text: &str| program("where", text, None).unwrap().0;
        let told = [
            of("rolling_mean(m.close, 20) > rolling_mean(m.close, 100)"),
            of("lag(rolling_mean(m.close, 20), 1) <= lag(rolling_mean(m.close, 100), 1)"),
            of("(rolling_max(m.high, 30) - rolling_min(m.low, 30)) / m.close"),
            of("m.hour >= 9 & m.spread < 0.01"),
        ];
        let told: Vec<&BarProgram> = told.iter().collect();
        let at_once = evaluate(&view, &span, bars.as_ref(), &[], &told).unwrap();
        let bits = |column: &BarColumn| -> Vec<u64> {
            column.values.iter().map(|v| v.to_bits()).collect()
        };
        for chunk in [1, 50, 999, 3_000, 5_000] {
            let in_chunks = evaluate_in_chunks(&view, &span, bars.as_ref(), &told, chunk)
                .unwrap()
                .expect("told in chunks");
            for (k, (chunks, once)) in in_chunks.iter().zip(&at_once).enumerate() {
                assert_eq!(chunks.reasons, once.reasons, "{k} in chunks of {chunk}");
                assert_eq!(bits(chunks), bits(once), "{k} in chunks of {chunk}");
            }
        }
        for text in [
            "m.close > ema(m.close, 20, start=first)",
            "m.close > d1.close",
            // Unknown where the price fell: a function of the last bars counts the known.
            "rolling_mean(log(pct_change(m.close, 1)), 3) > 0",
        ] {
            let not_told = of(text);
            let in_chunks =
                evaluate_in_chunks(&view, &span, bars.as_ref(), &[&not_told], 50).unwrap();
            assert!(in_chunks.is_none(), "{text}");
        }
    }

    /// A `let` taken by its name gives the cells its text written out gives: one read by
    /// several, one that reads others, a longer frame and another pair.
    #[test]
    fn a_let_taken_by_name_gives_the_cells_of_its_text_written_out() {
        let lets: BTreeMap<String, String> = [
            ("unit", "mean / mean"),
            ("mean", "rolling_mean(m.close, 7)"),
            ("gap", "(m.close - mean) / mean"),
            ("far", "gap > unit / 10000 | gap < 0 - unit / 10000"),
            (
                "up",
                "m.close > d1.close & eurusd.close > rolling_mean(eurusd.close, 9)",
            ),
            ("both", "if(far & up, gap * unit, mean / mean - unit)"),
            (
                "deep",
                "if(both > gap, rolling_mean(both, 5), both) + gap * (mean / mean - gap)",
            ),
        ]
        .into_iter()
        .map(|(name, text)| (name.to_owned(), text.to_owned()))
        .collect();
        let texts = [
            "deep > both & far",
            "rolling_mean(deep, 4) - deep * unit",
            "if(up, deep, gap) > unit - gap",
            "m.close > 0",
        ]
        .map(str::to_owned);
        assert_eq!(cells_by_name_are_those_written_out(&lets, &texts), 22);
    }

    /// The same of the rules of a script on disk (`QRP_TIMED_SCRIPT` names it; run by hand).
    #[test]
    #[ignore = "reads a script that is not in the repository"]
    fn the_lets_of_a_script_taken_by_name_give_the_cells_of_their_text_written_out() {
        let Ok(path) = std::env::var("QRP_TIMED_SCRIPT") else {
            return;
        };
        let script =
            qrp_strategy::fx_script::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        let keys = script.trial_keys();
        let lets: BTreeMap<String, String> = keys["let"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, text)| (name.clone(), text.as_str().unwrap().to_owned()))
            .collect();
        fn texts(value: &Value, found: &mut Vec<String>) {
            match value {
                Value::String(text) => found.push(text.clone()),
                Value::Array(values) => values.iter().for_each(|v| texts(v, found)),
                Value::Object(object) => object.values().for_each(|v| texts(v, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        for (key, value) in &keys {
            if key != "let" {
                texts(value, &mut found);
            }
        }
        let compared = cells_by_name_are_those_written_out(&lets, &found);
        eprintln!(
            "{} lets, {} texts, {compared} compared",
            lets.len(),
            found.len()
        );
        assert!(compared > 2 * lets.len());
    }

    #[test]
    fn a_window_extreme_is_the_highest_or_lowest_of_the_next_h() {
        let x = [3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0];
        let highest = window_extreme(&x, 3, true);
        assert_eq!(&highest[..5], &[4.0, 4.0, 5.0, 9.0, 9.0]);
        assert!(highest[5].is_nan() && highest[6].is_nan());
        let lowest = window_extreme(&x, 2, false);
        assert_eq!(&lowest[..6], &[1.0, 1.0, 1.0, 1.0, 5.0, 2.0]);
        assert_eq!(window_extreme(&x, 1, true), x);
        assert!(window_extreme(&x, 8, true).iter().all(|v| v.is_nan()));
    }

    #[test]
    fn a_measure_and_a_key_are_read_or_refused() {
        assert_eq!(
            measure("r", "fwd_return(12)"),
            Ok(Measure::Return(12, Side::Mid))
        );
        assert_eq!(
            measure("r", "fwd_return( 3 , short )"),
            Ok(Measure::Return(3, Side::Short))
        );
        assert_eq!(measure("r", "fwd_max_return(5)"), Ok(Measure::Max(5)));
        for wrong in [
            "fwd_return(0)",
            "fwd_return(1.5)",
            "fwd_return(10001)",
            "fwd_return(3, both)",
            "fwd_max_return(3, long)",
            "open_gap()",
            "fwd_return",
        ] {
            assert_eq!(
                measure("r", wrong).unwrap_err().code,
                "QQL_INVALID_EXPRESSION",
                "{wrong}"
            );
        }
        assert!(matches!(key("hour( time )"), Ok(KeySpec::Plain(Key::Hour))));
        assert!(matches!(key("key(m.weekday)"), Ok(KeySpec::Value(x)) if x == "m.weekday"));
        for wrong in ["code", "bucket(m.close, 5)", "key()", "regime(m.close > 1"] {
            assert_eq!(
                key(wrong).err().map(|e| e.code),
                Some("QQL_INVALID_GROUP_BY"),
                "{wrong}"
            );
        }
    }
}
