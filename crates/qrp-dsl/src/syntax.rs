//! Source layout (parameter and input/import declarations), tokenizer and expression parser.
//! Parsing stops at the first syntax diagnostic.

use qrp_data::Date;

use crate::diagnostic::{Diagnostic, Span};
use crate::functions::Function;
use crate::population::{
    CodeSet, MarketSet, PriceBand, Restriction, SCALE_CATEGORIES, ScaleSet, SectorSet,
};

/// Parentheses and call arguments nest at most this deep.
pub const MAX_GROUP_NESTING: usize = 64;
/// The expression tree is at most this deep.
pub const MAX_AST_DEPTH: usize = 256;

/// Which header grammar a source uses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// `input [primary] alias: interface`
    Feature,
    /// `import [primary] asset as alias`
    Strategy,
}

/// The data a declaration binds: one interface (Feature) or asset (Strategy) per kind.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Interface {
    EquityBar,
    Sector33,
    /// The 日本銀行 USD/JPY rate: one value per day for the whole market.
    UsdJpy,
    /// USD/JPY at two instants of each observed market day (`fx_session`): 09:00 in Japan and
    /// the exchange's close, from the 1-minute bars. One value per day for the whole market;
    /// read only by a QQL search's expressions ([`crate::Program::compile_query`]).
    FxSession,
    /// The bars of one currency pair in one frame (`fx_bar`): read only by the evaluation of
    /// a series of bars ([`crate::BarProgram`]), which is given the pair and the frame.
    FxBar,
    /// A series a provider declared (`import alt <relation> [key <entity>] as alias`,
    /// Strategy only): one value per day for the whole market, from the Data Plane's
    /// declared relation of that name. The relation and the entity are the declaration's
    /// ([`Decl::alt`]), not the interface's.
    Alt,
}

impl Interface {
    /// The interfaces an asset id names (`Alt` has none: its relation is written out).
    const ALL: [Interface; 5] = [
        Interface::EquityBar,
        Interface::Sector33,
        Interface::UsdJpy,
        Interface::FxSession,
        Interface::FxBar,
    ];

    pub fn interface_id(self) -> &'static str {
        match self {
            Interface::EquityBar => "equity_bar",
            Interface::Sector33 => "sector33",
            Interface::UsdJpy => "usdjpy",
            Interface::FxSession => "fx_session",
            Interface::FxBar => "fx_bar",
            Interface::Alt => "alt",
        }
    }

    pub fn asset_id(self) -> &'static str {
        match self {
            Interface::EquityBar => "jquants.equity.daily",
            Interface::Sector33 => "jquants.classification.sector33",
            Interface::UsdJpy => "boj.fx.usdjpy",
            // No Strategy imports it: a search's `inputs` declare it by its interface.
            Interface::FxSession => "gmo.fx.usdjpy.session",
            // No Strategy imports it yet: the pair and the frame are the evaluation's.
            Interface::FxBar => "fx_bar",
            Interface::Alt => "alt",
        }
    }

    fn from_interface_id(id: &str) -> Option<Interface> {
        Interface::ALL.into_iter().find(|i| i.interface_id() == id)
    }

    fn from_asset_id(id: &str) -> Option<Interface> {
        Interface::ALL
            .into_iter()
            .find(|i| !matches!(i, Interface::FxBar | Interface::FxSession) && i.asset_id() == id)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ParamValue {
    Int(i64),
    Number(f64),
    Bool(bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ParamKind {
    Int,
    Number,
    Bool,
}

impl ParamValue {
    pub fn kind(self) -> ParamKind {
        match self {
            ParamValue::Int(_) => ParamKind::Int,
            ParamValue::Number(_) => ParamKind::Number,
            ParamValue::Bool(_) => ParamKind::Bool,
        }
    }
}

/// `$name:value` — the declared type and the default (preview) value.
#[derive(Clone, PartialEq, Debug)]
pub struct ParamDecl {
    pub name: String,
    pub default: ParamValue,
    pub span: Span,
}

/// One `input` / `import` declaration.
#[derive(Clone, PartialEq, Debug)]
pub struct Decl {
    pub primary: bool,
    /// What the primary import restricts the population to (`import primary ... as s markets
    /// 111,112 price 500..5000`, Strategy only); [`Restriction::ALL`] without the clauses.
    pub restriction: Restriction,
    pub alias: String,
    pub interface: Interface,
    /// What an `alt` import reads; `None` for every other interface.
    pub alt: Option<AltSource>,
    pub span: Span,
}

/// The declared relation an `import alt` line names and the entity of it that is read.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct AltSource {
    /// The relation's name as `series_catalog` tells it (`<provider>.<dataset>.v<n>`).
    pub relation: String,
    /// The entity written as `key <entity>`; none: the whole-market entity [`ALT_MARKET`]
    /// (or, with `by jp_code`, one entity of each instrument).
    pub key: Option<String>,
    /// `by jp_code`: the series is of instruments, its entities J-Quants codes of them (4
    /// characters, or 5 with a `0` after them), read as one value per instrument and day.
    pub by_jp_code: bool,
    /// How old the period of the row a day reads may be, written on the line (`max_age 3d`,
    /// `max_age none`); there is no default, so that no limit is made without being seen.
    pub max_age: MaxAge,
}

/// The oldest the period of a row of an `import alt` series may be, in calendar days before
/// the observation day (docs/spec/dsl.md §3). A day whose row is older is `MISSING_FRESH_ROW`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MaxAge {
    /// `max_age <n>d`.
    Days(u32),
    /// `max_age none`: the latest row is read however old it is (written out on purpose).
    None,
}

impl MaxAge {
    /// The words of the line (`3d`, `none`).
    pub fn text(self) -> String {
        match self {
            MaxAge::Days(days) => format!("{days}d"),
            MaxAge::None => "none".to_owned(),
        }
    }

    /// The largest the limit may be written (a hundred years of days).
    pub const LARGEST: u32 = 36_500;
}

/// The entity of a series that is of the whole market (data.md 4.23).
pub const ALT_MARKET: &str = "*";

impl AltSource {
    /// The entity the rows of the series are kept under.
    pub fn entity(&self) -> &str {
        self.key.as_deref().unwrap_or(ALT_MARKET)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Literal {
    Int(i64),
    Number(f64),
    Bool(bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
    /// `max(a, b)` and `min(a, b)`: calls, never parsed from a symbol.
    Max,
    Min,
}

impl BinaryOp {
    /// The operations written with a symbol between two operands, from the one that binds
    /// loosest (`|`) to the ones that bind tightest (`*`, `/`).
    pub const WRITTEN: [BinaryOp; 12] = [
        BinaryOp::Or,
        BinaryOp::And,
        BinaryOp::Lt,
        BinaryOp::Le,
        BinaryOp::Gt,
        BinaryOp::Ge,
        BinaryOp::Eq,
        BinaryOp::Ne,
        BinaryOp::Add,
        BinaryOp::Sub,
        BinaryOp::Mul,
        BinaryOp::Div,
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Ge => ">=",
            BinaryOp::Eq => "==",
            BinaryOp::Ne => "!=",
            BinaryOp::And => "&",
            BinaryOp::Or => "|",
            BinaryOp::Max => "max",
            BinaryOp::Min => "min",
        }
    }

    fn from_symbol(symbol: &str) -> Option<BinaryOp> {
        Some(match symbol {
            "+" => BinaryOp::Add,
            "-" => BinaryOp::Sub,
            "*" => BinaryOp::Mul,
            "/" => BinaryOp::Div,
            "<" => BinaryOp::Lt,
            "<=" => BinaryOp::Le,
            ">" => BinaryOp::Gt,
            ">=" => BinaryOp::Ge,
            "==" => BinaryOp::Eq,
            "!=" => BinaryOp::Ne,
            "&" => BinaryOp::And,
            "|" => BinaryOp::Or,
            _ => return None,
        })
    }

    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge | BinaryOp::Eq | BinaryOp::Ne
        )
    }
}

pub type NodeId = usize;

/// The name of the held position's fields in a Strategy's Exit and exit1
/// (`position.entry_price`, `position.snap.<name>`, docs/spec/strategy.md).
pub const POSITION: &str = "position";

/// The prefix of the hindsight functions (`hindsight_min`, …): they read days after the
/// decision day, so only a `chart(…)` statement takes them (strategy.md §2.2). The DSL has no
/// such function; a call to one that reaches it is refused as `DSL_HINDSIGHT_NOT_ALLOWED`.
pub const HINDSIGHT_PREFIX: &str = "hindsight_";

/// The keywords of a Strategy's declarations (`snapshot <name> = …`, `track <name> = … when …`),
/// shared with the Strategy's line splitting and with the editor's Help.
pub const SNAPSHOT: &str = "snapshot";
pub const TRACK: &str = "track";
pub const WHEN: &str = "when";

/// Words an import alias may not take: the declaration keywords and the boolean literals.
pub const RESERVED_ALIASES: [&str; 6] = ["input", "import", "primary", "as", "true", "false"];

#[derive(Clone, PartialEq, Debug)]
pub enum NodeKind {
    Literal(Literal),
    /// An ISO timestamp literal (only valid as a `start` argument), in UTC microseconds.
    Timestamp(i64),
    /// `start=first`: the first day of the data the function's input can be read on.
    FirstDay,
    Param(String),
    /// `alias.field`, or a bare `alias` (`field` is `None`).
    Field {
        alias: String,
        field: Option<String>,
    },
    Unary(UnaryOp, NodeId),
    Binary(BinaryOp, NodeId, NodeId),
    /// Arguments by declared parameter position; `None` for an omitted optional one.
    Call(Function, Vec<Option<NodeId>>),
    /// `prev.name` (`back` 1) or `prev(name, back)` in a `carry` row: the value the row
    /// `row` of the source's rows had `back` bars before ([`CarryRow`]).
    Prev {
        row: usize,
        back: usize,
    },
    /// The name of a `carry` row: its value at this bar. In a row, of a row above it only.
    Carried(usize),
}

/// The most bars back a `prev(name, k)` reads.
pub const MAX_PREV_BACK: usize = 8;

/// `carry name = expression from first` before the expression of a source over bars: a
/// value carried from bar to bar. The rows of a source are one group, worked out bar by bar
/// from the first row to the last; `prev.name` in a row's expression is the value of the row
/// `name` (any row of the group) one bar before, and `from` what stands for it at the bars
/// that have no bar that far before them.
#[derive(Clone, PartialEq, Debug)]
pub struct CarryRow {
    pub name: String,
    /// The row's expression, a node of the source's tree (which holds the rows' nodes
    /// before the expression's own).
    pub root: NodeId,
    /// What the row is `from`, a node of the same tree.
    pub from: NodeId,
    /// The whole line.
    pub span: Span,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub span: Span,
}

/// The expression tree. Children always precede their parent in `nodes`.
#[derive(Clone, PartialEq, Debug)]
pub struct Ast {
    pub nodes: Vec<Node>,
    pub root: NodeId,
}

/// What tells one node from another when the same expression is written again: its kind, with
/// its children named by the nodes kept for them.
#[derive(PartialEq, Eq, Hash)]
enum Written {
    Int(i64),
    /// The bits of the number: `0.0` and `-0.0` are two.
    Number(u64),
    Bool(bool),
    Timestamp(i64),
    FirstDay,
    Param(String),
    Field(String, Option<String>),
    Unary(u8, NodeId),
    Binary(u8, NodeId, NodeId),
    Call(Function, Vec<Option<NodeId>>),
    Prev(usize, usize),
    Carried(usize),
}

impl Ast {
    /// The same expression with every part written more than once kept once (the first time
    /// it is written, with that span): a variable written out wherever it is read is read as
    /// one node by its readers. Children still precede their parent.
    #[cfg(test)]
    pub(crate) fn shared(&self) -> Ast {
        self.shared_with(&[]).0
    }

    /// [`Ast::shared`], and where the nodes `others` are in it.
    pub(crate) fn shared_with(&self, others: &[NodeId]) -> (Ast, Vec<NodeId>) {
        let mut kept: std::collections::HashMap<Written, NodeId> =
            std::collections::HashMap::with_capacity(self.nodes.len());
        let mut nodes: Vec<Node> = Vec::new();
        let mut now: Vec<NodeId> = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            let (written, kind) = match &node.kind {
                NodeKind::Literal(Literal::Int(v)) => (Written::Int(*v), node.kind.clone()),
                NodeKind::Literal(Literal::Number(v)) => {
                    (Written::Number(v.to_bits()), node.kind.clone())
                }
                NodeKind::Literal(Literal::Bool(v)) => (Written::Bool(*v), node.kind.clone()),
                NodeKind::Timestamp(at) => (Written::Timestamp(*at), node.kind.clone()),
                NodeKind::FirstDay => (Written::FirstDay, node.kind.clone()),
                NodeKind::Param(name) => (Written::Param(name.clone()), node.kind.clone()),
                NodeKind::Field { alias, field } => (
                    Written::Field(alias.clone(), field.clone()),
                    node.kind.clone(),
                ),
                NodeKind::Prev { row, back } => (Written::Prev(*row, *back), node.kind.clone()),
                NodeKind::Carried(row) => (Written::Carried(*row), node.kind.clone()),
                NodeKind::Unary(op, x) => (
                    Written::Unary(*op as u8, now[*x]),
                    NodeKind::Unary(*op, now[*x]),
                ),
                NodeKind::Binary(op, a, b) => (
                    Written::Binary(*op as u8, now[*a], now[*b]),
                    NodeKind::Binary(*op, now[*a], now[*b]),
                ),
                NodeKind::Call(function, args) => {
                    let args: Vec<Option<NodeId>> =
                        args.iter().map(|arg| arg.map(|a| now[a])).collect();
                    (
                        Written::Call(*function, args.clone()),
                        NodeKind::Call(*function, args),
                    )
                }
            };
            let id = *kept.entry(written).or_insert_with(|| {
                nodes.push(Node {
                    kind,
                    span: node.span,
                });
                nodes.len() - 1
            });
            now.push(id);
        }
        (
            Ast {
                root: now[self.root],
                nodes,
            },
            others.iter().map(|id| now[*id]).collect(),
        )
    }

    /// The nodes of `other` put after these, each child's place moved with it; where the
    /// root of `other` is now.
    fn append(&mut self, other: Ast) -> NodeId {
        let base = self.nodes.len();
        for node in other.nodes {
            let kind = match node.kind {
                NodeKind::Unary(op, x) => NodeKind::Unary(op, base + x),
                NodeKind::Binary(op, a, b) => NodeKind::Binary(op, base + a, base + b),
                NodeKind::Call(function, args) => NodeKind::Call(
                    function,
                    args.into_iter().map(|arg| arg.map(|a| base + a)).collect(),
                ),
                leaf => leaf,
            };
            self.nodes.push(Node {
                kind,
                span: node.span,
            });
        }
        base + other.root
    }
}

/// A source split into its declarations and parsed expression.
#[derive(Clone, PartialEq, Debug)]
pub struct Source {
    pub mode: Mode,
    pub params: Vec<ParamDecl>,
    pub decls: Vec<Decl>,
    /// The `carry` rows, in written order (none but in a source over bars).
    pub carries: Vec<CarryRow>,
    pub ast: Ast,
}

fn fail<T>(code: &'static str, message: impl Into<String>, span: Span) -> Result<T, Diagnostic> {
    Err(Diagnostic::new(code, message, span))
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub(crate) fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(is_ident_start) && chars.all(is_ident_char)
}

/// One source line: its text (without the newline) and the offset of its first character.
struct Line<'a> {
    text: &'a str,
    start: usize,
}

impl Line<'_> {
    fn span(&self) -> Span {
        Span::new(self.start, self.start + self.text.chars().count())
    }
}

fn lines(source: &str) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    for raw in source.split('\n') {
        let text = raw.strip_suffix('\r').unwrap_or(raw);
        out.push(Line { text, start });
        start += raw.chars().count() + 1;
    }
    out
}

fn starts_with_word(text: &str, word: &str) -> bool {
    text.strip_prefix(word)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// A source's parameter lines and declarations, and where its expression starts.
pub(crate) struct Header {
    pub params: Vec<ParamDecl>,
    pub decls: Vec<Decl>,
    /// The `carry` lines after the declarations.
    pub carries: Vec<CarryLine>,
    /// The character offset of the first expression line (the source's length when none).
    pub offset: usize,
}

/// A `carry name = expression from first` line, not yet read as expressions: the name, the
/// line, and the text and the character offset of the expression and of `first`.
pub(crate) struct CarryLine {
    pub name: String,
    pub span: Span,
    pub expression: (String, usize),
    pub from: (String, usize),
}

/// Reads `carry name = expression from first` (`from` is the last word `from` outside
/// parentheses).
fn parse_carry_line(line: &Line<'_>) -> Result<CarryLine, Diagnostic> {
    let invalid = || {
        Diagnostic::new(
            "DSL_CARRY_SYNTAX",
            "`carry 名前 = 式 from 初めの式` の形で書きます（例: `carry n = prev.n + 1 from 0`）",
            line.span(),
        )
    };
    let tokens = tokenize(line.text, line.start)?;
    let (Some(Tok::Ident(name)), Some(Tok::Sym("="))) =
        (tokens.get(1).map(|t| &t.tok), tokens.get(2).map(|t| &t.tok))
    else {
        return Err(invalid());
    };
    let mut depth = 0usize;
    let mut from = None;
    for (index, token) in tokens.iter().enumerate().skip(3) {
        match &token.tok {
            Tok::Sym("(") => depth += 1,
            Tok::Sym(")") => depth = depth.saturating_sub(1),
            Tok::Ident(word) if word == "from" && depth == 0 => from = Some(index),
            _ => {}
        }
    }
    let from = from.ok_or_else(invalid)?;
    let chars: Vec<char> = line.text.chars().collect();
    let cut = |start: usize, end: usize| -> (String, usize) {
        (
            chars[start - line.start..end - line.start].iter().collect(),
            start,
        )
    };
    let expression = cut(tokens[2].span.end, tokens[from].span.start);
    let first = cut(tokens[from].span.end, line.start + chars.len());
    if expression.0.trim().is_empty() || first.0.trim().is_empty() {
        return Err(invalid());
    }
    Ok(CarryLine {
        name: name.clone(),
        span: line.span(),
        expression,
        from: first,
    })
}

/// Parses a whole source: parameter lines, then declarations, then one expression.
#[cfg(test)]
pub fn parse_source(source: &str, mode: Mode) -> Result<Source, Diagnostic> {
    parse_source_bound(source, mode, &[], &[]).map(|(source, _)| source)
}

/// An expression read before, read by name inside another ([`parse_source_bound`]): its tree
/// (children before their parent) and how deep its groups nest.
pub(crate) type Part<'a> = (&'a Ast, usize);

/// [`parse_source`], with the identifiers at `refs` (the span of each in `source`, in
/// characters, and which of `parts` it names) read as that part in parentheses: the tree is
/// the one of the source with the part's text written out there, and the limits of nesting
/// are judged as for that text. Also how deep the groups of the whole nest.
pub(crate) fn parse_source_bound(
    source: &str,
    mode: Mode,
    refs: &[(Span, usize)],
    parts: &[Part<'_>],
) -> Result<(Source, usize), Diagnostic> {
    let Header {
        params,
        decls,
        carries: lines,
        offset,
    } = parse_header(source, mode)?;
    let expression: String = source.chars().skip(offset).collect();
    if expression.trim().is_empty() {
        let end = source.chars().count();
        return fail("DSL_EMPTY_EXPRESSION", "式が空です", Span::new(end, end));
    }
    let names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
    let carried: Vec<String> = lines.iter().map(|line| line.name.clone()).collect();
    let mut carries = Vec::with_capacity(lines.len());
    // One tree: what the rows are from (they read no row, so the kind of every row is known
    // before a row reads it), then the rows' expressions, then the expression's own nodes.
    let mut tree = Ast {
        nodes: Vec::new(),
        root: 0,
    };
    let read = |(text, at): &(String, usize), within: Within| -> Result<Ast, Diagnostic> {
        let mut parser = Parser::new(text, *at, &names)?;
        (parser.carried, parser.within) = (&carried, within);
        parser.parse_deepest().map(|(ast, _)| ast)
    };
    let mut firsts = Vec::with_capacity(lines.len());
    for line in &lines {
        firsts.push(tree.append(read(&line.from, Within::From)?));
    }
    for (row, line) in lines.iter().enumerate() {
        carries.push(CarryRow {
            name: line.name.clone(),
            root: tree.append(read(&line.expression, Within::Row(row))?),
            from: firsts[row],
            span: line.span,
        });
    }
    let mut parser = Parser::new(&expression, offset, &names)?;
    parser.parts = parts;
    parser.carried = &carried;
    for (span, which) in refs {
        let named = parser.tokens.iter_mut().find(|token| {
            token.span.start == span.start
                && token.span.end == span.end
                && matches!(token.tok, Tok::Ident(_))
        });
        match named {
            Some(token) if *which < parts.len() => token.tok = Tok::Part(*which),
            _ => return fail("DSL_UNEXPECTED_TOKEN", "予期しない記号です", *span),
        }
    }
    let (ast, deepest) = parser.parse_deepest()?;
    let ast = if carries.is_empty() {
        ast
    } else {
        tree.root = tree.append(ast);
        tree
    };
    Ok((
        Source {
            mode,
            params,
            decls,
            carries,
            ast,
        },
        deepest,
    ))
}

/// The parameter lines and declarations of `source` (everything before the expression).
pub(crate) fn parse_header(source: &str, mode: Mode) -> Result<Header, Diagnostic> {
    if source.trim().is_empty() {
        return fail("DSL_EMPTY_EXPRESSION", "式が空です", Span::default());
    }
    let lines = lines(source);
    let mut index = 0;
    let skip_blank = |index: &mut usize| {
        while *index < lines.len() && lines[*index].text.trim().is_empty() {
            *index += 1;
        }
    };
    let mut params: Vec<ParamDecl> = Vec::new();
    skip_blank(&mut index);
    while index < lines.len() {
        let line = &lines[index];
        let text = line.text.trim();
        if !(text.starts_with('$') && text.contains(':')) {
            break;
        }
        let param = parse_param_line(text, line.span())?;
        if params.iter().any(|p| p.name == param.name) {
            return fail(
                "DSL_DUPLICATE_PARAMETER",
                format!("parameter `${}` が重複しています", param.name),
                line.span(),
            );
        }
        params.push(param);
        index += 1;
        skip_blank(&mut index);
    }

    let (keyword, other) = match mode {
        Mode::Feature => ("input", "import"),
        Mode::Strategy => ("import", "input"),
    };
    let mut decls: Vec<Decl> = Vec::new();
    while index < lines.len() {
        let line = &lines[index];
        let text = line.text.trim();
        if starts_with_word(text, other) {
            return match mode {
                Mode::Feature => fail(
                    "DSL_FEATURE_IMPORT_NOT_ALLOWED",
                    "Featureでは `import` ではなく `input [primary] alias: interface` でデータを宣言します",
                    line.span(),
                ),
                Mode::Strategy => fail(
                    "DSL_INPUT_NOT_ALLOWED",
                    "Strategyでは `input` ではなく `import [primary] asset as alias` でデータを宣言します",
                    line.span(),
                ),
            };
        }
        if !starts_with_word(text, keyword) {
            break;
        }
        let decl = match mode {
            Mode::Feature => parse_input_line(text, line.span())?,
            Mode::Strategy => parse_import_line(text, line.span())?,
        };
        if decls.iter().any(|d| d.alias == decl.alias) {
            return fail(
                "DSL_DUPLICATE_IMPORT_ALIAS",
                format!("alias `{}` が重複しています", decl.alias),
                line.span(),
            );
        }
        if Function::from_name(&decl.alias).is_some()
            || RESERVED_ALIASES.contains(&decl.alias.as_str())
        {
            return fail(
                "DSL_IMPORT_ALIAS_COLLISION",
                format!("`{}` は予約語のためaliasに使えません", decl.alias),
                line.span(),
            );
        }
        decls.push(decl);
        index += 1;
        skip_blank(&mut index);
    }
    if decls.is_empty() {
        let span = lines.get(index).map_or(Span::default(), Line::span);
        return match mode {
            Mode::Feature => fail(
                "DSL_INPUT_REQUIRED",
                "Featureは `input [primary] alias: interface` でデータを宣言します",
                span,
            ),
            Mode::Strategy => fail(
                "DSL_IMPORT_REQUIRED",
                "Strategyは `import [primary] asset as alias` でデータを宣言します",
                span,
            ),
        };
    }
    let primaries: Vec<&Decl> = decls.iter().filter(|d| d.primary).collect();
    if primaries.len() > 1 {
        return fail(
            "DSL_MULTIPLE_PRIMARY",
            "primaryは1つだけ宣言できます",
            primaries[1].span,
        );
    }
    if let Some(market) = primaries
        .iter()
        .find(|d| matches!(d.interface, Interface::UsdJpy | Interface::FxSession))
    {
        return fail(
            "DSL_INVALID_PRIMARY",
            "為替（USD/JPY）は銘柄の入力ではないので、primaryにできません",
            market.span,
        );
    }
    // `carry name = …` lines: a name and `=` after the word, so an expression that begins
    // with an alias called `carry` is still the expression.
    let mut carries: Vec<CarryLine> = Vec::new();
    while index < lines.len() {
        let line = &lines[index];
        let rest = line.text.trim_start();
        let named = starts_with_word(rest, "carry")
            && tokenize(line.text, line.start).is_ok_and(|tokens| {
                matches!(
                    (tokens.get(1).map(|t| &t.tok), tokens.get(2).map(|t| &t.tok)),
                    (Some(Tok::Ident(_)), Some(Tok::Sym("=")))
                )
            });
        if !named {
            break;
        }
        let carry = parse_carry_line(line)?;
        let name = carry.name.as_str();
        let taken = carries.iter().any(|c| c.name == name)
            || decls.iter().any(|d| d.alias == name)
            || Function::from_name(name).is_some()
            || RESERVED_ALIASES.contains(&name)
            || ["prev", "first", "from", "carry"].contains(&name);
        if taken {
            return fail(
                "DSL_CARRY_NAME",
                format!(
                    "`{name}` は `carry` の名前に使えません（入力の名前・関数の名前・ほかの `carry` の名前と重なっています）"
                ),
                line.span(),
            );
        }
        carries.push(carry);
        index += 1;
        skip_blank(&mut index);
    }
    let offset = lines.get(index).map_or(source.chars().count(), |l| l.start);
    Ok(Header {
        params,
        decls,
        carries,
        offset,
    })
}

fn parse_param_line(text: &str, span: Span) -> Result<ParamDecl, Diagnostic> {
    let invalid = || {
        fail(
            "DSL_INVALID_PARAMETER_DECLARATION",
            "parameterの宣言は `$name:value` の形で書きます",
            span,
        )
    };
    let Some((name, value)) = text[1..].split_once(':') else {
        return invalid();
    };
    let name = name.trim_end();
    let value = value.trim();
    if !is_identifier(name) || value.is_empty() || value.contains(char::is_whitespace) {
        return invalid();
    }
    let default = if value == "true" || value == "false" {
        ParamValue::Bool(value == "true")
    } else if is_int_text(value) {
        match value.parse::<i64>() {
            Ok(v) => ParamValue::Int(v),
            Err(_) => {
                return fail(
                    "DSL_PARAMETER_TYPE",
                    format!("`${name}` の値が整数の範囲を超えています"),
                    span,
                );
            }
        }
    } else if is_number_text(value) {
        let v: f64 = value.parse().map_err(|_| {
            Diagnostic::new(
                "DSL_PARAMETER_TYPE",
                format!("`${name}` の値が読めません"),
                span,
            )
        })?;
        if !v.is_finite() {
            return fail(
                "DSL_PARAMETER_NONFINITE",
                format!("`${name}` の値は有限でなければなりません"),
                span,
            );
        }
        ParamValue::Number(v)
    } else {
        return fail(
            "DSL_PARAMETER_TYPE",
            format!("`${name}` の値は整数・小数・true・falseのいずれかです"),
            span,
        );
    };
    Ok(ParamDecl {
        name: name.to_owned(),
        default,
        span,
    })
}

/// `-?(0|[1-9][0-9]*)`
fn is_int_text(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
}

/// `-?((0|[1-9][0-9]*)(\.[0-9]*)?|\.[0-9]+)([eE][+-]?[0-9]+)?`
fn is_number_text(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some(("", frac)) => !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit()),
        Some((int, frac)) => is_int_text(int) && frac.bytes().all(|b| b.is_ascii_digit()),
        None => is_int_text(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|e| {
        let digits = e.strip_prefix(['+', '-']).unwrap_or(e);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    });
    mantissa_ok && exponent_ok && !mantissa.starts_with('-')
}

fn parse_input_line(text: &str, span: Span) -> Result<Decl, Diagnostic> {
    let malformed = || {
        fail(
            "DSL_MALFORMED_INPUT",
            "入力の宣言は `input [primary] alias: interface` の形で書きます",
            span,
        )
    };
    let rest = text["input".len()..].trim_start();
    let (primary, rest) = match rest.strip_prefix("primary") {
        Some(after) if after.starts_with(char::is_whitespace) => (true, after.trim_start()),
        _ => (false, rest),
    };
    let Some((alias, interface)) = rest.split_once(':') else {
        return malformed();
    };
    let (alias, interface) = (alias.trim_end(), interface.trim());
    // `input primary s: equity_bar markets 111,112 price 500..5000`: the clauses restrict the
    // population of the primary (QQL's `inputs`; a saved Feature cannot carry them).
    let (interface, restriction) = match interface.split_once(char::is_whitespace) {
        Some((interface, clause)) => {
            let words: Vec<&str> = clause.split_whitespace().collect();
            // A clause word with nothing after it is not a clause (as before `price`).
            if words.len() < 2 || !is_clause(words[0]) {
                return malformed();
            }
            if !primary {
                return fail(
                    "DSL_RESTRICTION_NOT_PRIMARY",
                    "`markets`・`sectors`・`scales`・`price` は `input primary` にだけ書けます（母集団を絞る節です）",
                    span,
                );
            }
            (interface, parse_restriction(&words, span)?)
        }
        None => (interface, Restriction::ALL),
    };
    if !is_identifier(alias) || !is_identifier(interface) {
        return malformed();
    }
    let Some(interface) = Interface::from_interface_id(interface) else {
        return fail(
            "DSL_UNKNOWN_INTERFACE",
            format!("データinterface `{interface}` はありません"),
            span,
        );
    };
    Ok(Decl {
        primary,
        restriction,
        alias: alias.to_owned(),
        interface,
        alt: None,
        span,
    })
}

/// QQL's `inputs` text with each `markets` / `price` clause in its canonical form (codes
/// sorted, all three codes written as none, `markets` before `price`, numbers as `f64`
/// prints them), so that the same universe is the same query. A line without a clause, or
/// one that does not parse (the compile reports that), is unchanged.
pub fn normalize_inputs(text: &str) -> String {
    text.lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with("input")
                && trimmed.split_whitespace().any(is_clause)
                && let Ok(decl) = parse_input_line(trimmed, Span::default())
            {
                return format!(
                    "input {}{}: {}{}",
                    if decl.primary { "primary " } else { "" },
                    decl.alias,
                    decl.interface.interface_id(),
                    decl.restriction
                        .text()
                        .map(|clauses| format!(" {clauses}"))
                        .unwrap_or_default()
                );
            }
            line.to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the `input primary` line among QQL's `inputs` text restricts the population to
/// ([`Restriction::ALL`] without a primary or a clause).
pub fn input_restriction(text: &str) -> Restriction {
    text.lines()
        .map(str::trim)
        .filter(|line| line.starts_with("input"))
        .filter_map(|line| parse_input_line(line, Span::default()).ok())
        .find(|decl| decl.primary)
        .map_or(Restriction::ALL, |decl| decl.restriction)
}

/// What the `import primary` line among the Strategy declarations `text` restricts the
/// population to ([`Restriction::ALL`] without a primary, without a clause or when the line
/// does not parse: the compile reports that).
pub fn declared_restriction(text: &str) -> Restriction {
    text.lines()
        .map(str::trim)
        .filter(|line| line.starts_with("import primary"))
        .find_map(|line| parse_import_line(line, Span::default()).ok())
        .map_or(Restriction::ALL, |decl| decl.restriction)
}

/// Whether a program that declares `import alt …` is refused by the compile
/// (`DSL_FEATURE_SHUT`): a handed-out build keeps the feature shut where the expression is
/// read, so that a saved Strategy, an operation and the nightly computation of the derived
/// states are refused as a request is, one Strategy at a time (docs/spec/runtime.md 1.11).
static SHUT_ALT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets the kinds of import line the compile refuses (`alt` of `import alt …`); the Service
/// sets it once when it starts, from the list a handed-out build is shut with.
pub fn shut_import_kinds(kinds: &[&str]) {
    SHUT_ALT.store(kinds.contains(&"alt"), std::sync::atomic::Ordering::Relaxed);
}

/// The kinds of the import lines `text` declares, the way the parser reads a declaration: a
/// line that begins (after its blanks) with the word `import`, split at any white space (a
/// tab, a run of spaces, a full-width space), and the word after it (`alt` of `import alt …`,
/// `primary` of `import primary …`, otherwise the asset). The Service reads it to keep a
/// kind shut in a handed-out build without compiling what it is sent.
pub fn import_kinds(text: &str) -> Vec<&str> {
    text.split('\n')
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("import"))
                .then(|| words.next())
                .flatten()
        })
        .collect()
}

/// The series an `import alt` line of `text` reads (the lines are read the way the parser reads
/// a declaration, [`import_kinds`]; a line that does not parse is none: the compile says
/// why). What a record of a computation says it read, from the text it was asked with.
pub fn alt_imports(text: &str) -> Vec<AltSource> {
    text.split('\n')
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let ["import", "alt", rest @ ..] = words.as_slice() else {
                return None;
            };
            parse_alt_import(false, rest, Span::default())
                .ok()
                .and_then(|decl| decl.alt)
        })
        .collect()
}

fn parse_import_line(text: &str, span: Span) -> Result<Decl, Diagnostic> {
    let malformed = || {
        fail(
            "DSL_MALFORMED_IMPORT",
            "importの宣言は `import [primary] asset as alias` の形で書きます",
            span,
        )
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    let (primary, words) = match words.as_slice() {
        ["import", "primary", rest @ ..] => (true, rest),
        ["import", rest @ ..] => (false, rest),
        _ => return malformed(),
    };
    if let ["alt", rest @ ..] = words {
        let decl = parse_alt_import(primary, rest, span)?;
        if SHUT_ALT.load(std::sync::atomic::Ordering::Relaxed) {
            return fail(
                "DSL_FEATURE_SHUT",
                "系列を読む式（import alt）は、この版では使えません（FEATURE_SHUT: alt-series。結果に読んだ系列を残す形ができるまで配る版では塞いでいます）",
                span,
            );
        }
        return Ok(decl);
    }
    // `asset as alias` by position, then only the `markets` / `price` clauses: an alias may
    // be spelled `markets` or `price` (it was valid before the clauses).
    let [asset, "as", alias, tail @ ..] = words else {
        return malformed();
    };
    let clauses = match tail {
        [] => None,
        [first, ..] if is_clause(first) => Some(tail),
        _ => return malformed(),
    };
    let asset_ok = !asset.is_empty()
        && asset
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if !asset_ok || !is_identifier(alias) {
        return malformed();
    }
    let Some(interface) = Interface::from_asset_id(asset) else {
        return fail(
            "DSL_UNKNOWN_ASSET",
            format!("asset `{asset}` はありません"),
            span,
        );
    };
    let restriction = match clauses {
        None => Restriction::ALL,
        Some(_) if !primary => {
            return fail(
                "DSL_RESTRICTION_NOT_PRIMARY",
                "`markets`・`sectors`・`scales`・`price` は `import primary` にだけ書けます（母集団を絞る節です）",
                span,
            );
        }
        Some(words) => parse_restriction(words, span)?,
    };
    Ok(Decl {
        primary,
        restriction,
        alias: (*alias).to_owned(),
        interface,
        alt: None,
        span,
    })
}

/// `import alt <relation> [key <entity> | by jp_code] max_age <n>d|none as <alias>` (the words
/// after `alt`): a series a provider declared, read as one value per day for the whole market,
/// for one of its entities, or for each instrument by the code the entities are named with.
/// `max_age` is not left out: how old the row read may be is written on the line.
fn parse_alt_import(primary: bool, words: &[&str], span: Span) -> Result<Decl, Diagnostic> {
    let malformed = || {
        fail(
            "DSL_MALFORMED_IMPORT",
            "alt の宣言は `import alt <relation> [key <entity> | by jp_code] max_age <n>d|none as alias` の形で書きます（relation は series_catalog が言う名前、例: `import alt my.catch.v1 key XA-PORT max_age 3d as c`、銘柄ごとの系列は `import alt my.visits.v1 by jp_code max_age 5d as v`）",
            span,
        )
    };
    let [relation, rest @ ..] = words else {
        return malformed();
    };
    let (alias, middle) = match rest {
        [middle @ .., "as", alias] => (alias, middle),
        _ => return malformed(),
    };
    // The words between the relation and `as`: an optional `key <entity>` or `by jp_code`,
    // then `max_age <n>d|none`.
    let (key, by_jp_code, age) = match middle {
        ["key", key, age @ ..] => (Some(*key), false, age),
        ["by", "jp_code", age @ ..] => (None, true, age),
        age => (None, false, age),
    };
    let named = |text: &str, extra: &[char]| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || extra.contains(&c))
    };
    if !named(relation, &['.']) || key.is_some_and(|key| !named(key, &['.', '-', '*'])) {
        return malformed();
    }
    if !is_identifier(alias) {
        return malformed();
    }
    let max_age = match age {
        [] => {
            return fail(
                "DSL_ALT_MAX_AGE_REQUIRED",
                "alt の宣言には、読む行の期間が何日前まで古くてよいかを `max_age` で書きます（例: `max_age 3d`＝判断日の3暦日前の期間の行まで読む。古さの上限をつけないときは `max_age none` と書く）。系列が遅れたり途切れたりしたとき、前の値を黙って使わないためです",
                span,
            );
        }
        ["max_age", "none"] => MaxAge::None,
        ["max_age", text] => match text
            .strip_suffix('d')
            .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|digits| digits.parse::<u32>().ok())
        {
            Some(days) if days <= MaxAge::LARGEST => MaxAge::Days(days),
            _ => {
                return fail(
                    "DSL_MALFORMED_IMPORT",
                    format!(
                        "max_age は日数に `d` を付けた `3d`（0〜{}。暦日）か `none` で書きます（`{text}` は読めません）",
                        MaxAge::LARGEST
                    ),
                    span,
                );
            }
        },
        _ => return malformed(),
    };
    if primary {
        return fail(
            "DSL_ALT_NOT_PRIMARY",
            "alt の系列は銘柄の入力ではないので、primary にできません（`import primary` は銘柄の日足だけ）",
            span,
        );
    }
    Ok(Decl {
        primary: false,
        restriction: Restriction::ALL,
        alias: (*alias).to_owned(),
        interface: Interface::Alt,
        alt: Some(AltSource {
            relation: (*relation).to_owned(),
            key: key.map(str::to_owned),
            by_jp_code,
            max_age,
        }),
        span,
    })
}

/// Whether a word starts a restriction clause.
fn is_clause(word: &str) -> bool {
    matches!(word, "codes" | "markets" | "sectors" | "scales" | "price")
}

/// The `markets 111,112`, `sectors 3050,3100`, `scales core30,large70` and `price 500..5000`
/// clauses (each at most once, in any order; `words` start with a clause word).
fn parse_restriction(words: &[&str], span: Span) -> Result<Restriction, Diagnostic> {
    let (mut markets, mut sectors, mut scales, mut band) = (None, None, None, None);
    let mut codes = None;
    let mut at = 0;
    while at < words.len() {
        let end = (at + 1..words.len())
            .find(|k| is_clause(words[*k]))
            .unwrap_or(words.len());
        let body = &words[at + 1..end];
        let twice = |clause: &str| {
            fail(
                "DSL_INVALID_RESTRICTION",
                format!("`{clause}` の節が2回あります"),
                span,
            )
        };
        match words[at] {
            "codes" if codes.is_some() => return twice("codes"),
            "codes" => codes = Some(parse_codes(body, span)?),
            "markets" if markets.is_some() => return twice("markets"),
            "markets" => markets = Some(parse_markets(body, span)?),
            "sectors" if sectors.is_some() => return twice("sectors"),
            "sectors" => sectors = Some(parse_sectors(body, span)?),
            "scales" if scales.is_some() => return twice("scales"),
            "scales" => scales = Some(parse_scales(body, span)?),
            _ if band.is_some() => return twice("price"),
            _ => band = Some(parse_price_band(body, span)?),
        }
        at = end;
    }
    Ok(Restriction {
        codes: codes.unwrap_or(CodeSet::ALL),
        markets: markets.unwrap_or(MarketSet::ALL),
        sectors: sectors.unwrap_or(SectorSet::ALL),
        scales: scales.unwrap_or(ScaleSet::ALL),
        band: band.unwrap_or(PriceBand::NONE),
    })
}

/// The codes of a `codes 1357,1570` clause (commas between codes, spaces around them are
/// allowed): the instruments the population is, by the 4 characters of their code.
fn parse_codes(words: &[&str], span: Span) -> Result<CodeSet, Diagnostic> {
    let text: String = words.concat();
    let items: Vec<&str> = text.split(',').collect();
    CodeSet::from_codes(&items).ok_or_else(|| {
        Diagnostic::new(
            "DSL_INVALID_RESTRICTION",
            format!(
                "`codes` には銘柄コード（4文字。数字と英大文字）をコンマで区切って、1〜{}個書きます",
                CodeSet::MAX
            ),
            span,
        )
    })
}

/// The `500..5000` of a `price` clause: the unadjusted close of the day must be at least the
/// first number and at most the second; either may be left out (`500..`, `..5000`), not both.
fn parse_price_band(words: &[&str], span: Span) -> Result<PriceBand, Diagnostic> {
    let invalid = |message: String| Diagnostic::new("DSL_INVALID_PRICE_BAND", message, span);
    let text: String = words.concat();
    let Some((lo, hi)) = text.split_once("..") else {
        return Err(invalid(
            "`price` は `price 500..5000`（円。片側だけなら `500..` か `..5000`）の形で書きます"
                .into(),
        ));
    };
    let number = |x: &str| -> Result<Option<f64>, Diagnostic> {
        if x.is_empty() {
            return Ok(None);
        }
        match x.parse::<f64>() {
            Ok(v) if v.is_finite() && v > 0.0 => Ok(Some(v)),
            _ => Err(invalid(format!(
                "`price` の下限・上限は0より大きい数（円）です（`{x}` は書けません）"
            ))),
        }
    };
    let (lo, hi) = (number(lo)?, number(hi)?);
    if lo.is_none() && hi.is_none() {
        return Err(invalid("`price` には下限か上限のどちらかを書きます".into()));
    }
    if lo.zip(hi).is_some_and(|(l, h)| l > h) {
        return Err(invalid("`price` の下限が上限より大きくなっています".into()));
    }
    PriceBand::new(lo, hi).ok_or_else(|| invalid("`price` の範囲が正しくありません".into()))
}

/// The codes of a `markets 111,112` clause (commas between codes, spaces around them are
/// free).
fn parse_markets(words: &[&str], span: Span) -> Result<MarketSet, Diagnostic> {
    let invalid = |message: String| fail("DSL_INVALID_MARKETS", message, span);
    let mut codes = Vec::new();
    for item in words.join(" ").split(',') {
        let item = item.trim();
        match item.parse::<u32>() {
            Ok(code) if MarketSet::CODES.contains(&code) => codes.push(code),
            _ => {
                return invalid(format!(
                    "`markets` には 111（プライム）・112（スタンダード）・113（グロース）をコンマで区切って書きます（`{item}` は書けません）"
                ));
            }
        }
    }
    MarketSet::from_codes(&codes).ok_or_else(|| {
        Diagnostic::new(
            "DSL_INVALID_MARKETS",
            "`markets` に市場区分のコードがありません",
            span,
        )
    })
}

/// The items of a clause body: comma-separated words, spaces around them free; `None` when
/// an item is empty.
fn clause_items(words: &[&str]) -> Option<Vec<String>> {
    let items: Vec<String> = words
        .join(" ")
        .split(',')
        .map(|item| item.trim().to_owned())
        .collect();
    items.iter().all(|item| !item.is_empty()).then_some(items)
}

/// The codes of a `sectors 3050,3100` clause: 東証33業種コード（4桁）.
fn parse_sectors(words: &[&str], span: Span) -> Result<SectorSet, Diagnostic> {
    let invalid = |message: String| Diagnostic::new("DSL_INVALID_SECTORS", message, span);
    let items = clause_items(words).ok_or_else(|| {
        invalid("`sectors` には東証33業種のコード（`3050` など）をコンマで区切って書きます".into())
    })?;
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    SectorSet::from_codes(&refs).ok_or_else(|| {
        let bad = refs
            .iter()
            .find(|code| SectorSet::from_codes(&[**code]).is_none())
            .copied()
            .unwrap_or_default();
        invalid(format!(
            "`sectors` に書けるのは東証33業種のコード（`0050`〜`9050`）です（`{bad}` は書けません）"
        ))
    })
}

/// The words of a `scales core30,large70` clause: `core30`・`large70`・`mid400`・`small1`・
/// `small2`.
fn parse_scales(words: &[&str], span: Span) -> Result<ScaleSet, Diagnostic> {
    let all = SCALE_CATEGORIES.map(|(word, _)| word).join("・");
    let invalid = |message: String| Diagnostic::new("DSL_INVALID_SCALES", message, span);
    let items = clause_items(words)
        .ok_or_else(|| invalid(format!("`scales` には {all} をコンマで区切って書きます")))?;
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    ScaleSet::from_words(&refs).ok_or_else(|| {
        let bad = refs
            .iter()
            .find(|word| ScaleSet::from_words(&[**word]).is_none())
            .copied()
            .unwrap_or_default();
        invalid(format!(
            "`scales` に書けるのは {all} です（`{bad}` は書けません）"
        ))
    })
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Tok {
    Ident(String),
    Number(String),
    Param(String),
    Text(String),
    Sym(&'static str),
    Dot,
    Eof,
    /// An identifier that names an expression read before ([`parse_source_bound`]).
    Part(usize),
}

#[derive(Clone, Debug)]
pub(crate) struct Token {
    pub tok: Tok,
    pub span: Span,
}

const DOUBLE: [&str; 4] = ["<=", ">=", "==", "!="];
const SINGLE: [&str; 14] = [
    "+", "-", "*", "/", "<", ">", "&", "|", "!", "(", ")", ",", "=", "@",
];

pub(crate) fn tokenize(text: &str, offset: usize) -> Result<Vec<Token>, Diagnostic> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let span = |a: usize, b: usize| Span::new(offset + a, offset + b);
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if c == '$' {
            let mut j = i + 1;
            if j >= chars.len() || !is_ident_start(chars[j]) {
                return fail(
                    "DSL_INVALID_PARAMETER_REFERENCE",
                    "`$` の後にはparameter名を書きます",
                    span(i, i + 1),
                );
            }
            while j < chars.len() && is_ident_char(chars[j]) {
                j += 1;
            }
            tokens.push(Token {
                tok: Tok::Param(chars[i + 1..j].iter().collect()),
                span: span(i, j),
            });
            i = j;
            continue;
        }
        if c == '\'' || c == '"' {
            let Some(len) = chars[i + 1..].iter().position(|&q| q == c) else {
                return fail(
                    "DSL_INVALID_START",
                    "日時literalの引用符が閉じていません",
                    span(i, chars.len()),
                );
            };
            let end = i + 1 + len;
            tokens.push(Token {
                tok: Tok::Text(chars[i + 1..end].iter().collect()),
                span: span(i, end + 1),
            });
            i = end + 1;
            continue;
        }
        if is_ident_start(c) {
            let mut j = i;
            while j < chars.len() && is_ident_char(chars[j]) {
                j += 1;
            }
            tokens.push(Token {
                tok: Tok::Ident(chars[i..j].iter().collect()),
                span: span(i, j),
            });
            i = j;
            continue;
        }
        let digit = |k: usize| chars.get(k).is_some_and(char::is_ascii_digit);
        if c.is_ascii_digit() || (c == '.' && digit(i + 1)) {
            let mut j = i;
            while digit(j) {
                j += 1;
            }
            if chars.get(j) == Some(&'.') {
                j += 1;
                while digit(j) {
                    j += 1;
                }
            }
            if matches!(chars.get(j), Some('e' | 'E')) {
                let mut k = j + 1;
                if matches!(chars.get(k), Some('+' | '-')) {
                    k += 1;
                }
                if digit(k) {
                    while digit(k) {
                        k += 1;
                    }
                    j = k;
                }
            }
            tokens.push(Token {
                tok: Tok::Number(chars[i..j].iter().collect()),
                span: span(i, j),
            });
            i = j;
            continue;
        }
        if c == '.' {
            tokens.push(Token {
                tok: Tok::Dot,
                span: span(i, i + 1),
            });
            i += 1;
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        if let Some(op) = DOUBLE.iter().find(|op| **op == two) {
            tokens.push(Token {
                tok: Tok::Sym(op),
                span: span(i, i + 2),
            });
            i += 2;
            continue;
        }
        if let Some(op) = SINGLE.iter().find(|op| op.starts_with(c)) {
            tokens.push(Token {
                tok: Tok::Sym(op),
                span: span(i, i + 1),
            });
            i += 1;
            continue;
        }
        return fail(
            "DSL_UNRECOGNIZED_TOKEN",
            format!("`{c}` は式に書けません"),
            span(start, start + 1),
        );
    }
    tokens.push(Token {
        tok: Tok::Eof,
        span: span(chars.len(), chars.len()),
    });
    Ok(tokens)
}

/// Parses `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SS[.ffffff](Z|±HH:MM)` into UTC microseconds.
pub(crate) fn parse_timestamp(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    // A date alone is that day's 00:00 UTC.
    if b.len() == 10 {
        return Some(i64::from(Date::parse(text)?.0) * 86_400_000_000);
    }
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let date = Date::parse(&text[..10])?;
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut rest = &text[19..];
    let mut micros = 0i64;
    if let Some(after) = rest.strip_prefix('.') {
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=6).contains(&digits) {
            return None;
        }
        let frac = &after[..digits];
        micros = frac.parse::<i64>().ok()? * 10i64.pow(6 - digits as u32);
        rest = &after[digits..];
    }
    let offset_seconds = if rest == "Z" {
        0
    } else {
        let rb = rest.as_bytes();
        if rb.len() != 6 || !(rb[0] == b'+' || rb[0] == b'-') || rb[3] != b':' || rest == "-00:00" {
            return None;
        }
        let (h, m) = (num_of(&rest[1..3])?, num_of(&rest[4..6])?);
        if h > 23 || m > 59 {
            return None;
        }
        let magnitude = h * 3600 + m * 60;
        if rb[0] == b'+' { magnitude } else { -magnitude }
    };
    let seconds = i64::from(date.0) * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds;
    Some(seconds * 1_000_000 + micros)
}

fn num_of(text: &str) -> Option<i64> {
    text.bytes()
        .all(|c| c.is_ascii_digit())
        .then(|| text.parse().ok())?
}

struct Parser<'a> {
    tokens: Vec<Token>,
    index: usize,
    nodes: Vec<Node>,
    depth: Vec<usize>,
    nesting: usize,
    /// The deepest `nesting` came to.
    deepest: usize,
    params: &'a [String],
    parts: &'a [Part<'a>],
    /// The names of the source's `carry` rows.
    carried: &'a [String],
    within: Within,
}

/// What the parser reads: the expression of the source, the expression of a `carry` row, or
/// what a row is `from`.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Within {
    Expression,
    Row(usize),
    From,
}

impl<'a> Parser<'a> {
    fn new(text: &str, offset: usize, params: &'a [String]) -> Result<Parser<'a>, Diagnostic> {
        Ok(Parser {
            tokens: tokenize(text, offset)?,
            index: 0,
            nodes: Vec::new(),
            depth: Vec::new(),
            nesting: 0,
            deepest: 0,
            params,
            parts: &[],
            carried: &[],
            within: Within::Expression,
        })
    }

    /// The tree of the part `which`, put after the nodes there are: what its text in
    /// parentheses would be read as here.
    fn part(&mut self, which: usize, span: Span) -> Result<NodeId, Diagnostic> {
        let (ast, nests) = self.parts[which];
        // In parentheses its groups would nest below the ones open here.
        if self.nesting + nests > MAX_GROUP_NESTING {
            return fail(
                "DSL_NESTING_TOO_DEEP",
                format!("括弧・引数の入れ子が{MAX_GROUP_NESTING}段を超えています"),
                span,
            );
        }
        self.deepest = self.deepest.max(self.nesting + nests);
        let base = self.nodes.len();
        for node in &ast.nodes {
            let kind = match &node.kind {
                NodeKind::Unary(op, x) => NodeKind::Unary(*op, base + x),
                NodeKind::Binary(op, a, b) => NodeKind::Binary(*op, base + a, base + b),
                NodeKind::Call(function, args) => NodeKind::Call(
                    *function,
                    args.iter().map(|arg| arg.map(|a| base + a)).collect(),
                ),
                leaf => leaf.clone(),
            };
            self.node(kind, span)?;
        }
        Ok(base + ast.root)
    }

    fn parse_deepest(mut self) -> Result<(Ast, usize), Diagnostic> {
        let root = self.parse_or()?;
        if self.is_sym("=")
            && let NodeKind::Field { alias, field: None } = &self.nodes[root].kind
        {
            return fail(
                "DSL_NAMED_EXPRESSION",
                format!("名前付きの途中式（`{alias} = ...`）は書けません。式に直接書いてください"),
                self.span(root).to(self.current().span),
            );
        }
        if self.current().tok != Tok::Eof {
            return fail(
                "DSL_UNEXPECTED_TOKEN",
                "予期しない記号です",
                self.current().span,
            );
        }
        let deepest = self.deepest;
        Ok((
            Ast {
                nodes: self.nodes,
                root,
            },
            deepest,
        ))
    }

    fn current(&self) -> &Token {
        &self.tokens[self.index]
    }

    fn peek(&self) -> &Token {
        &self.tokens[(self.index + 1).min(self.tokens.len() - 1)]
    }

    fn is_sym(&self, symbol: &str) -> bool {
        matches!(self.current().tok, Tok::Sym(s) if s == symbol)
    }

    fn accept(&mut self, symbol: &str) -> Option<Span> {
        if self.is_sym(symbol) {
            let span = self.current().span;
            self.index += 1;
            Some(span)
        } else {
            None
        }
    }

    fn expect(&mut self, symbol: &str) -> Result<Span, Diagnostic> {
        match self.accept(symbol) {
            Some(span) => Ok(span),
            None => fail(
                "DSL_EXPECTED_TOKEN",
                format!("`{symbol}` が必要です"),
                self.current().span,
            ),
        }
    }

    fn node(&mut self, kind: NodeKind, span: Span) -> Result<NodeId, Diagnostic> {
        let children: Vec<NodeId> = match &kind {
            NodeKind::Unary(_, a) => vec![*a],
            NodeKind::Binary(_, a, b) => vec![*a, *b],
            NodeKind::Call(_, args) => args.iter().flatten().copied().collect(),
            _ => Vec::new(),
        };
        let depth = 1 + children.iter().map(|c| self.depth[*c]).max().unwrap_or(0);
        if depth > MAX_AST_DEPTH {
            return fail(
                "DSL_NESTING_TOO_DEEP",
                format!("式の入れ子が{MAX_AST_DEPTH}段を超えています"),
                span,
            );
        }
        self.nodes.push(Node { kind, span });
        self.depth.push(depth);
        Ok(self.nodes.len() - 1)
    }

    fn span(&self, id: NodeId) -> Span {
        self.nodes[id].span
    }

    fn binary(&mut self, symbol: &str, left: NodeId, right: NodeId) -> Result<NodeId, Diagnostic> {
        let op = BinaryOp::from_symbol(symbol).expect("binary operator");
        let span = self.span(left).to(self.span(right));
        self.node(NodeKind::Binary(op, left, right), span)
    }

    fn parse_or(&mut self) -> Result<NodeId, Diagnostic> {
        if self.nesting >= MAX_GROUP_NESTING {
            return fail(
                "DSL_NESTING_TOO_DEEP",
                format!("括弧・引数の入れ子が{MAX_GROUP_NESTING}段を超えています"),
                self.current().span,
            );
        }
        self.nesting += 1;
        self.deepest = self.deepest.max(self.nesting);
        let mut node = self.parse_and()?;
        while self.accept("|").is_some() {
            let right = self.parse_and()?;
            node = self.binary("|", node, right)?;
        }
        self.nesting -= 1;
        Ok(node)
    }

    fn parse_and(&mut self) -> Result<NodeId, Diagnostic> {
        let mut node = self.parse_comparison()?;
        while self.accept("&").is_some() {
            let right = self.parse_comparison()?;
            node = self.binary("&", node, right)?;
        }
        Ok(node)
    }

    fn comparison_symbol(&self) -> Option<&'static str> {
        match self.current().tok {
            Tok::Sym(s) if ["<", "<=", ">", ">=", "==", "!="].contains(&s) => Some(s),
            _ => None,
        }
    }

    fn parse_comparison(&mut self) -> Result<NodeId, Diagnostic> {
        let node = self.parse_sum()?;
        let Some(symbol) = self.comparison_symbol() else {
            return Ok(node);
        };
        if matches!(self.nodes[node].kind, NodeKind::Unary(UnaryOp::Not, _)) {
            return fail(
                "DSL_NOT_PRECEDENCE",
                "`!` は比較より強く結びつきます。`!(a > b)` と書いてください",
                self.span(node).to(self.current().span),
            );
        }
        self.index += 1;
        let right = self.parse_sum()?;
        let node = self.binary(symbol, node, right)?;
        if self.comparison_symbol().is_some() {
            return fail(
                "DSL_UNEXPECTED_TOKEN",
                "比較演算子は連鎖できません",
                self.current().span,
            );
        }
        Ok(node)
    }

    fn parse_sum(&mut self) -> Result<NodeId, Diagnostic> {
        let mut node = self.parse_product()?;
        while let Tok::Sym(s @ ("+" | "-")) = self.current().tok {
            self.index += 1;
            let right = self.parse_product()?;
            node = self.binary(s, node, right)?;
        }
        Ok(node)
    }

    fn parse_product(&mut self) -> Result<NodeId, Diagnostic> {
        let mut node = self.parse_unary()?;
        while let Tok::Sym(s @ ("*" | "/")) = self.current().tok {
            self.index += 1;
            let right = self.parse_unary()?;
            node = self.binary(s, node, right)?;
        }
        Ok(node)
    }

    fn parse_unary(&mut self) -> Result<NodeId, Diagnostic> {
        let mut prefixes = Vec::new();
        while let Tok::Sym(s @ ("-" | "!")) = self.current().tok {
            prefixes.push((s, self.current().span));
            self.index += 1;
        }
        let mut node = self.parse_primary()?;
        for (symbol, span) in prefixes.into_iter().rev() {
            let op = if symbol == "-" {
                UnaryOp::Neg
            } else {
                UnaryOp::Not
            };
            let span = span.to(self.span(node));
            node = self.node(NodeKind::Unary(op, node), span)?;
        }
        Ok(node)
    }

    fn parse_primary(&mut self) -> Result<NodeId, Diagnostic> {
        let token = self.current().clone();
        match token.tok {
            Tok::Text(text) => {
                self.index += 1;
                match parse_timestamp(&text) {
                    Some(micros) => self.node(NodeKind::Timestamp(micros), token.span),
                    None => fail(
                        "DSL_INVALID_START",
                        format!(
                            "\"{text}\" は使えません。日付（例: start=\"2026-05-25\"）か `start=first`（データの先頭）か、時刻とUTCオフセットまで書いた日時（例: start=\"2026-05-25T00:00:00Z\"）にしてください"
                        ),
                        token.span,
                    ),
                }
            }
            Tok::Number(text) => {
                self.index += 1;
                let literal = if text.contains(['.', 'e', 'E']) {
                    let value: f64 = text.parse().map_err(|_| {
                        Diagnostic::new(
                            "DSL_INVALID_NUMERIC_LITERAL",
                            "数値が読めません",
                            token.span,
                        )
                    })?;
                    if !value.is_finite() {
                        return fail(
                            "DSL_NONFINITE_LITERAL",
                            "数値literalは有限でなければなりません",
                            token.span,
                        );
                    }
                    Literal::Number(value)
                } else {
                    match text.parse::<i64>() {
                        Ok(value) => Literal::Int(value),
                        Err(_) => {
                            return fail(
                                "DSL_INVALID_NUMERIC_LITERAL",
                                "整数literalが範囲を超えています",
                                token.span,
                            );
                        }
                    }
                };
                self.node(NodeKind::Literal(literal), token.span)
            }
            Tok::Param(name) => {
                self.index += 1;
                if !self.params.contains(&name) {
                    return fail(
                        "DSL_UNDECLARED_PARAMETER",
                        format!("parameter `${name}` は宣言されていません"),
                        token.span,
                    );
                }
                self.node(NodeKind::Param(name), token.span)
            }
            Tok::Part(which) => {
                self.index += 1;
                self.part(which, token.span)
            }
            Tok::Ident(name) => {
                self.index += 1;
                if name == "true" || name == "false" {
                    return self.node(NodeKind::Literal(Literal::Bool(name == "true")), token.span);
                }
                if !self.carried.is_empty()
                    && let Some(node) = self.parse_carried(&name, token.span)?
                {
                    return Ok(node);
                }
                if self.is_sym("(") {
                    return self.parse_call(name, token.span);
                }
                if name == "first" && self.current().tok != Tok::Dot {
                    return self.node(NodeKind::FirstDay, token.span);
                }
                if self.current().tok == Tok::Dot {
                    self.index += 1;
                    let field = self.current().clone();
                    let Tok::Ident(field_name) = field.tok else {
                        return fail(
                            "DSL_UNEXPECTED_TOKEN",
                            "`.` の後にはfield名を書きます",
                            field.span,
                        );
                    };
                    self.index += 1;
                    let mut field_name = field_name;
                    let mut end = field.span;
                    // `position.snap.<name>` and `position.track.<name>`: a snapshot or a track
                    // of the position (Strategy Exit and exit1 only, checked by the type
                    // checker).
                    if name == POSITION
                        && (field_name == "snap" || field_name == "track")
                        && self.current().tok == Tok::Dot
                    {
                        let kind = field_name.clone();
                        self.index += 1;
                        let declared = self.current().clone();
                        let Tok::Ident(declared_name) = declared.tok else {
                            return fail(
                                "DSL_UNEXPECTED_TOKEN",
                                if kind == "snap" {
                                    "`position.snap.` の後にはsnapshotの名前を書きます"
                                } else {
                                    "`position.track.` の後にはtrackの名前を書きます"
                                },
                                declared.span,
                            );
                        };
                        self.index += 1;
                        field_name = format!("{kind}.{declared_name}");
                        end = declared.span;
                    }
                    if self.current().tok == Tok::Dot {
                        return fail(
                            "DSL_UNEXPECTED_TOKEN",
                            "参照できるのは `alias.field` だけです",
                            self.current().span,
                        );
                    }
                    return self.node(
                        NodeKind::Field {
                            alias: name,
                            field: Some(field_name),
                        },
                        token.span.to(end),
                    );
                }
                self.node(
                    NodeKind::Field {
                        alias: name,
                        field: None,
                    },
                    token.span,
                )
            }
            Tok::Sym("(") => {
                self.index += 1;
                let child = self.parse_or()?;
                let close = self.expect(")")?;
                self.nodes[child].span = token.span.to(close);
                Ok(child)
            }
            _ => fail("DSL_EXPECTED_EXPRESSION", "式が必要です", token.span),
        }
    }

    /// In a source with `carry` rows: `prev.name`, `prev(name)`, `prev(name, k)` and a row's
    /// bare name, the identifier `name` just read; `None` for any other identifier.
    fn parse_carried(&mut self, name: &str, span: Span) -> Result<Option<NodeId>, Diagnostic> {
        let row_of = |parser: &Self, token: &Token| match &token.tok {
            Tok::Ident(word) => parser.carried.iter().position(|c| c == word),
            _ => None,
        };
        if name == "prev" {
            let dotted = self.current().tok == Tok::Dot;
            if !dotted && !self.is_sym("(") {
                return Ok(None);
            }
            let Some(row) = row_of(self, self.peek()) else {
                // `prev.close` of an input called `prev`, or a function's own refusal.
                return if dotted {
                    Ok(None)
                } else {
                    fail(
                        "DSL_PREV_NAME",
                        "`prev(名前)`・`prev(名前, k)` の名前は `carry` の行の名前です",
                        self.peek().span,
                    )
                };
            };
            let name_span = self.peek().span;
            self.index += 2;
            let mut back = 1;
            let mut end = name_span;
            if !dotted {
                if self.accept(",").is_some() {
                    let token = self.current().clone();
                    back = match &token.tok {
                        Tok::Number(text) => text.parse::<usize>().unwrap_or(0),
                        _ => 0,
                    };
                    if !(1..=MAX_PREV_BACK).contains(&back) {
                        return fail(
                            "DSL_PREV_BACK",
                            format!(
                                "`prev(名前, k)` の k は 1〜{MAX_PREV_BACK} の整数を数字で書きます"
                            ),
                            token.span,
                        );
                    }
                    self.index += 1;
                }
                end = self.expect(")")?;
            }
            let span = span.to(end);
            if !matches!(self.within, Within::Row(_)) {
                return fail(
                    "DSL_PREV_ELSEWHERE",
                    "`prev` は `carry` の行の式の中だけで書けます（行の外で前の足の値を読むには `lag(名前, 1)`、初めの式 `from` には書けません）",
                    span,
                );
            }
            return self.node(NodeKind::Prev { row, back }, span).map(Some);
        }
        let Some(row) = self.carried.iter().position(|c| c == name) else {
            return Ok(None);
        };
        match self.within {
            Within::Expression => {}
            Within::Row(own) if row < own => {}
            Within::Row(_) => {
                return fail(
                    "DSL_CARRY_ORDER",
                    format!(
                        "`{name}` のこの足の値は、この行ではまだ決まっていません（読めるのは上の行だけ）。前の足の値は `prev.{name}` と書きます"
                    ),
                    span,
                );
            }
            Within::From => {
                return fail(
                    "DSL_CARRY_FROM",
                    "初めの式（`from` の後）には、`carry` の名前も `prev` も書けません",
                    span,
                );
            }
        }
        self.node(NodeKind::Carried(row), span).map(Some)
    }

    fn parse_call(&mut self, name: String, name_span: Span) -> Result<NodeId, Diagnostic> {
        let Some(function) = Function::from_name(&name) else {
            if name.starts_with(HINDSIGHT_PREFIX) {
                return fail(
                    "DSL_HINDSIGHT_NOT_ALLOWED",
                    format!(
                        "`{name}` は判断日より後の値を読む後知恵の関数で、`chart(…)` の式の最も外側にだけ書けます（売買・Feature・QQLの式には使えません。売買に使えるのは確定版、確認遅れ k の谷・山です）"
                    ),
                    name_span,
                );
            }
            return fail("DSL_UNKNOWN_FUNCTION", unknown_function(&name), name_span);
        };
        self.expect("(")?;
        let params = function.params();
        let mut args: Vec<Option<NodeId>> = vec![None; params.len()];
        let mut positional = 0;
        let mut saw_named = false;
        let mut invalid = false;
        if !self.is_sym(")") {
            loop {
                let named = match (&self.current().tok, &self.peek().tok) {
                    (Tok::Ident(arg), Tok::Sym("=")) => Some((arg.clone(), self.current().span)),
                    _ => None,
                };
                if let Some((arg, arg_span)) = named {
                    self.index += 2;
                    saw_named = true;
                    let value = self.parse_or()?;
                    match params.iter().position(|p| p.name == arg) {
                        Some(i) if args[i].is_some() && i >= positional => {
                            return fail(
                                "DSL_DUPLICATE_ARGUMENT",
                                format!("引数 `{arg}` が重複しています"),
                                arg_span,
                            );
                        }
                        Some(i) if args[i].is_none() => args[i] = Some(value),
                        _ => invalid = true,
                    }
                } else {
                    if saw_named {
                        return fail(
                            "DSL_ARGUMENT_ORDER",
                            "位置引数はnamed引数より前に書きます",
                            self.current().span,
                        );
                    }
                    let value = self.parse_or()?;
                    if positional < args.len() {
                        args[positional] = Some(value);
                    } else {
                        invalid = true;
                    }
                    positional += 1;
                }
                if self.accept(",").is_none() {
                    break;
                }
                if self.is_sym(")") {
                    return fail(
                        "DSL_EXPECTED_EXPRESSION",
                        "末尾のカンマは書けません",
                        self.current().span,
                    );
                }
            }
        }
        let close = self.expect(")")?;
        let missing = params
            .iter()
            .zip(&args)
            .any(|(p, a)| a.is_none() && p.default.is_none());
        if invalid || missing {
            let names: Vec<&str> = params.iter().map(|p| p.name).collect();
            return fail(
                "DSL_INVALID_ARGUMENTS",
                format!("`{name}` の引数は ({}) です", names.join(", ")),
                name_span,
            );
        }
        self.node(NodeKind::Call(function, args), name_span.to(close))
    }
}

/// The function whose name is closest to `name` (at most 2 edits; ties go to the first
/// in [`Function::ALL`]), for the unknown-function message. With none that close, the one
/// function `name` shortens (`pct_chg` for `pct_change`: its letters in order, 4 or more of
/// them), when there is exactly one. Before both, a name other tools use for one of the
/// functions ([`NAMED_ELSEWHERE`], [`WORDS_ELSEWHERE`]): `sma` is `rolling_mean`, not `wma`.
fn nearest_function(name: &str) -> Option<&'static str> {
    let known = |full: &str| Function::ALL.iter().map(|f| f.name()).find(|n| *n == full);
    if let Some((_, here)) = NAMED_ELSEWHERE.iter().find(|(other, _)| *other == name) {
        return known(here);
    }
    let reworded: Vec<&str> = name
        .split('_')
        .map(|word| {
            WORDS_ELSEWHERE
                .iter()
                .find(|(other, _)| *other == word)
                .map_or(word, |(_, here)| here)
        })
        .collect();
    if let Some(here) = known(&reworded.join("_")) {
        return Some(here);
    }
    let target: Vec<char> = name.chars().collect();
    // A short name is near almost any other short name (`sd` is 2 edits from `if`): the
    // edits allowed grow with the name.
    let near_enough = match target.len() {
        0..=2 => 0,
        3..=4 => 1,
        _ => 2,
    };
    if let Some((_, near)) = Function::ALL
        .iter()
        .map(|f| (edit_distance(&target, f.name()), f.name()))
        .filter(|(d, _)| *d <= near_enough)
        .min_by_key(|(d, _)| *d)
    {
        return Some(near);
    }
    if target.len() < 4 {
        return None;
    }
    let shortens = |full: &str| {
        let mut letters = target.iter();
        let mut next = letters.next();
        for c in full.chars() {
            if next == Some(&c) {
                next = letters.next();
            }
        }
        next.is_none()
    };
    let mut long = Function::ALL
        .iter()
        .map(|f| f.name())
        .filter(|full| shortens(full));
    match (long.next(), long.next()) {
        (Some(one), None) => Some(one),
        _ => None,
    }
}

/// The message for a call of `name`, which is no function: what it may have meant.
fn unknown_function(name: &str) -> String {
    let indicator = |name: &str| {
        format!(
            "`{name}` は組み込みの関数ではありません。保存した分析指標にあれば `{name}(入力, 引数名=値)` で呼べます（無ければ式で書きます）"
        )
    };
    if INDICATORS.contains(&name) {
        return format!("関数 `{name}` はありません。{}", indicator(name));
    }
    if let Some(near) = nearest_function(name) {
        return format!("関数 `{name}` はありません。`{near}` のことですか");
    }
    let Some(stem) = numbered(name) else {
        return format!("関数 `{name}` はありません");
    };
    let numbers = "期間などの数は名前に付けず引数に書きます";
    if INDICATORS.contains(&stem) {
        return format!("関数 `{name}` はありません。{numbers}。{}", indicator(stem));
    }
    let meant = Function::ALL
        .iter()
        .map(|f| f.name())
        .find(|full| *full == stem)
        .or_else(|| nearest_function(stem));
    match meant {
        Some(function) => {
            format!("関数 `{name}` はありません。{numbers}（`{function}(…)` の引数）")
        }
        None => format!(
            "関数 `{name}` はありません。{numbers}（保存した分析指標は `名前(入力, 引数名=値)` で呼びます）"
        ),
    }
}

/// Indicators people call by these names that are no function here (they are written with
/// the functions, or saved as a 分析指標 and called by name): the nearest spelling would
/// mislead (`rsi` is 1 edit from `rci`).
const INDICATORS: &[&str] = &[
    "rsi", "atr", "macd", "adx", "dmi", "cci", "stoch", "bb", "bbands", "obv", "mfi", "vwap",
];

/// The name before the digits a name ends with (`rsi` of `rsi14`, `ema` of `ema_20`): a
/// period written into the name, as other tools' columns are often called.
fn numbered(name: &str) -> Option<&str> {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let stem = stem.strip_suffix('_').unwrap_or(stem);
    (stem.len() < name.len() && !stem.is_empty()).then_some(stem)
}

/// Whole names other tools (pandas, Pine Script, spreadsheets) use for a function here.
const NAMED_ELSEWHERE: &[(&str, &str)] = &[
    ("sma", "rolling_mean"),
    ("ma", "rolling_mean"),
    ("rma", "wilder_mean"),
    ("stdev", "rolling_std"),
    ("stddev", "rolling_std"),
    ("sd", "rolling_std"),
    ("std", "rolling_std"),
    ("highest", "rolling_max"),
    ("lowest", "rolling_min"),
    ("shift", "lag"),
    ("diff", "difference"),
    ("change", "difference"),
    ("roc", "pct_change"),
    ("cumsum", "cumulative_sum"),
    ("cummax", "cumulative_max"),
    ("barssince", "bars_since"),
    ("valuewhen", "value_when"),
    ("zscore", "rolling_zscore"),
];

/// Words of a name (between `_`) other tools use for a word here: `rolling_avg` is
/// `rolling_mean`.
const WORDS_ELSEWHERE: &[(&str, &str)] = &[
    ("avg", "mean"),
    ("average", "mean"),
    ("stdev", "std"),
    ("stddev", "std"),
    ("sd", "std"),
    ("highest", "max"),
    ("lowest", "min"),
    ("correlation", "corr"),
    ("cum", "cumulative"),
    ("moving", "rolling"),
];

/// The names of `names` closest to `name` (at most 2 edits), the closest first, at most 5:
/// for the unknown-field message.
pub(crate) fn nearest_names(name: &str, names: &[&'static str]) -> Vec<&'static str> {
    let target: Vec<char> = name.chars().collect();
    let mut near: Vec<(usize, &'static str)> = names
        .iter()
        .map(|n| (edit_distance(&target, n), *n))
        .filter(|(d, _)| *d <= 2)
        .collect();
    near.sort_by_key(|(d, _)| *d);
    near.into_iter().take(5).map(|(_, n)| n).collect()
}

/// Levenshtein distance with adjacent transpositions counted as one edit.
fn edit_distance(a: &[char], b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut d: Vec<Vec<usize>> = (0..=a.len())
        .map(|i| {
            (0..=b.len())
                .map(|j| if i == 0 { j } else { i * usize::from(j == 0) })
                .collect()
        })
        .collect();
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name close to a function's, or the one function it shortens, is suggested; a name
    /// that shortens several, or none, is not.
    #[test]
    fn an_unknown_function_names_the_one_it_is_close_to_or_shortens() {
        assert_eq!(nearest_function("pct_chnage"), Some("pct_change"));
        assert_eq!(nearest_function("pct_chg"), Some("pct_change"));
        // A name from elsewhere comes before the nearest spelling (`sma` is 1 edit from `wma`).
        assert_eq!(nearest_function("sma"), Some("rolling_mean"));
        assert_eq!(nearest_function("rolling_avg"), Some("rolling_mean"));
        assert_eq!(nearest_function("moving_average"), Some("rolling_mean"));
        assert_eq!(nearest_function("rolling_stddev"), Some("rolling_std"));
        // A short name is not near another short name by its spelling alone.
        assert_eq!(nearest_function("sd"), Some("rolling_std"));
        assert_eq!(nearest_function("zz"), None);
        assert_eq!(nearest_function("lga"), Some("lag"));
        assert_eq!(numbered("rsi14"), Some("rsi"));
        assert_eq!(numbered("ema_20"), Some("ema"));
        assert_eq!(numbered("rsi"), None);
        assert_eq!(numbered("14"), None);
        // An indicator that is no function is not sent to the nearest spelling (`rci`).
        assert!(unknown_function("rsi").contains("組み込みの関数ではありません"));
        assert!(!unknown_function("rsi").contains("rci"));
        assert!(unknown_function("rsi14").contains("`rsi(入力, 引数名=値)`"));
        assert!(unknown_function("ma25").contains("`rolling_mean(…)` の引数"));
        assert!(unknown_function("ema_20").contains("`ema(…)` の引数"));
        assert!(unknown_function("zzz9").contains("`名前(入力, 引数名=値)`"));
        assert_eq!(unknown_function("zzz"), "関数 `zzz` はありません");
        for name in INDICATORS {
            assert!(Function::from_name(name).is_none(), "{name}");
        }
        for (_, here) in NAMED_ELSEWHERE {
            assert!(Function::ALL.iter().any(|f| f.name() == *here), "{here}");
        }
        assert_eq!(nearest_function("roll"), None);
        assert_eq!(nearest_function("zzzz"), None);
        assert_eq!(
            nearest_names("volum", &["open", "volume", "turnover"]),
            ["volume"]
        );
        assert!(nearest_names("nonexistent", &["open", "volume"]).is_empty());
    }

    /// An expression written with the same part many times over is kept with the part once,
    /// and reads as the same text.
    #[test]
    fn a_part_written_again_is_kept_once_and_the_text_is_what_it_was() {
        let part = "(m.close - lag(m.close, 3)) / rolling_mean(m.high - m.low, 14)";
        let source = parse_source(
            &format!(
                "input primary m: fx_bar\nif({part} > 0.5, {part}, -({part})) + 0.0 + -0.0 + {part}"
            ),
            Mode::Feature,
        )
        .unwrap();
        let shared = Source {
            ast: source.ast.shared(),
            ..source.clone()
        };
        assert!(shared.ast.nodes.len() * 2 < source.ast.nodes.len());
        assert_eq!(
            crate::canonical::canonical_text(&shared),
            crate::canonical::canonical_text(&source)
        );
        // Children precede their parent, and the first place a part is written is its span.
        for (id, node) in shared.ast.nodes.iter().enumerate() {
            let children: Vec<NodeId> = match &node.kind {
                NodeKind::Unary(_, a) => vec![*a],
                NodeKind::Binary(_, a, b) => vec![*a, *b],
                NodeKind::Call(_, args) => args.iter().flatten().copied().collect(),
                _ => Vec::new(),
            };
            assert!(children.iter().all(|child| *child < id));
            assert!(
                source
                    .ast
                    .nodes
                    .iter()
                    .any(|n| n == node || n.span == node.span)
            );
        }
        // `-0.0` is written as the negation of `0.0`: one number, kept once.
        let zeros = shared
            .ast
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Literal(Literal::Number(v)) if v == 0.0));
        assert_eq!(zeros.count(), 1);
    }

    #[test]
    fn the_written_operators_are_the_symbols_the_parser_takes() {
        for op in BinaryOp::WRITTEN {
            assert_eq!(BinaryOp::from_symbol(op.symbol()), Some(op));
        }
        // Exhaustive: an operation added to the enum is placed here, and in WRITTEN when it
        // has a symbol.
        let written = |op: BinaryOp| match op {
            BinaryOp::Max | BinaryOp::Min => false,
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::And
            | BinaryOp::Or => true,
        };
        assert!(BinaryOp::WRITTEN.into_iter().all(written));
        assert!(!written(BinaryOp::Max) && BinaryOp::from_symbol("max").is_none());
    }

    #[test]
    fn number_and_int_texts_follow_the_declaration_grammar() {
        assert!(is_int_text("20") && is_int_text("-3") && is_int_text("0"));
        assert!(!is_int_text("007") && !is_int_text("1.0"));
        assert!(is_number_text("0.5") && is_number_text("-1e-3") && is_number_text(".5"));
        assert!(is_number_text("1.") && !is_number_text("e5") && !is_number_text("--1"));
    }

    #[test]
    fn timestamps_are_dates_or_have_an_explicit_offset() {
        let midnight = i64::from(Date::parse("2025-01-01").unwrap().0) * 86_400 * 1_000_000;
        assert_eq!(parse_timestamp("2025-01-01T00:00:00Z"), Some(midnight));
        assert_eq!(parse_timestamp("2025-01-01T09:00:00+09:00"), Some(midnight));
        assert_eq!(parse_timestamp("2025-01-01"), Some(midnight));
        assert_eq!(parse_timestamp("2025-02-30"), None);
        assert_eq!(parse_timestamp("2025-1-01"), None);
        assert_eq!(parse_timestamp("2025-01-01T00:00:00"), None);
        assert_eq!(parse_timestamp("2025-01-01T00:00:00-00:00"), None);
        assert_eq!(parse_timestamp("2025-02-30T00:00:00Z"), None);
    }
}
