//! The editor's analysis of a Feature source (docs/spec/dsl.md §1 「解析」): diagnostics,
//! the output type, parameter declarations, a name / description draft and the outline.
//! The meaning comes from the `qrp-dsl` checker only.

use std::collections::BTreeSet;

use qrp_dsl::expand::{self, Call, Compiled, Expanded, FeatureLookup};
use qrp_dsl::{
    Diagnostic, Kind, Literal, Mode, NodeId, NodeKind, ParamValue, Program, Scope, Type, UnaryOp,
    reads_from_start, warmup_observations,
};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct DiagnosticOut {
    pub code: &'static str,
    pub message: String,
    /// Character (Unicode scalar) offsets `[start, end)`.
    pub span: SpanOut,
    /// An unknown field's: the fields the alias has (the message then has the near ones only).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub known_fields: Vec<String>,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanOut {
    pub start: usize,
    pub end: usize,
}

impl From<&Diagnostic> for DiagnosticOut {
    fn from(d: &Diagnostic) -> DiagnosticOut {
        let (message, known) = d.known_fields();
        DiagnosticOut {
            code: d.code,
            message: message.to_owned(),
            known_fields: known.into_iter().map(str::to_owned).collect(),
            span: SpanOut {
                start: d.span.start,
                end: d.span.end,
            },
        }
    }
}

/// A call of a saved Feature in the source, and the expression it stands for.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct CallOut {
    pub name: String,
    pub feature_id: String,
    /// The version the call resolved to (the latest visible one when the call names none).
    pub version: u32,
    pub span: SpanOut,
    pub expanded: String,
}

impl From<&Call> for CallOut {
    fn from(call: &Call) -> CallOut {
        CallOut {
            name: call.name.clone(),
            feature_id: call.feature_id.clone(),
            version: call.version,
            span: SpanOut {
                start: call.span.start,
                end: call.span.end,
            },
            expanded: call.expanded.clone(),
        }
    }
}

#[derive(Serialize, Debug)]
pub struct Output {
    /// `Instrument`, `Market` or `Group`.
    pub scope: &'static str,
    /// The `sector33` alias of a Group output.
    pub group_alias: Option<String>,
    /// `number` or `condition`.
    pub kind: &'static str,
    /// The unit of a number (`Ratio`, `Price<JPY>`, ...).
    pub unit: Option<String>,
    /// The full type, e.g. `Series<Instrument,Ratio>`.
    pub type_label: String,
    /// Whether the root is an aggregation (`sum`, `count`, `mean`, `group_*`): the Preview
    /// then returns admitted / excluded counts per day.
    pub aggregate: bool,
}

#[derive(Serialize, Debug)]
pub struct Parameter {
    pub name: String,
    /// `Int`, `Number` or `Bool`.
    pub kind: &'static str,
    pub default: Value,
}

#[derive(Serialize, Debug)]
pub struct Input {
    pub alias: String,
    pub interface_id: &'static str,
    pub primary: bool,
}

#[derive(Serialize, Debug)]
pub struct Draft {
    pub name: String,
    pub description: String,
}

/// One node of the expression.
#[derive(Serialize, Debug)]
pub struct OutlineNode {
    /// `call`, `binary`, `unary`, `field`, `param`, `literal` or `timestamp`.
    pub kind: &'static str,
    /// The function name, operator, `alias.field`, `$name` or literal text.
    pub label: String,
    pub span: SpanOut,
    pub type_label: String,
    /// `(argument name, node)` for calls (omitted optional arguments are left out);
    /// operands for operators with an empty name.
    pub children: Vec<(String, OutlineNode)>,
}

#[derive(Serialize, Debug)]
pub struct Analysis {
    /// Errors that stop Preview and save. Empty when the source checks.
    pub diagnostics: Vec<DiagnosticOut>,
    /// Errors that stop only the save (`DSL_ADJUSTED_SCALE_OUTPUT`).
    pub save_diagnostics: Vec<DiagnosticOut>,
    pub output: Option<Output>,
    pub parameters: Vec<Parameter>,
    pub inputs: Vec<Input>,
    /// The `alias.field` data references of the expression, in first-use order.
    pub fields: Vec<String>,
    pub draft: Option<Draft>,
    pub outline: Option<OutlineNode>,
    /// Observations read before an output day (prefix functions' history before `start`
    /// not included).
    pub warmup_observations: Option<usize>,
    /// Whether a prefix function also reads every observation from its explicit `start` on.
    pub reads_from_start: bool,
    pub digest: Option<String>,
    /// The calls of saved Features, with the expression each stands for.
    pub calls: Vec<CallOut>,
}

pub fn analyze(source: &str, lookup: &dyn FeatureLookup) -> Analysis {
    let (program, expanded) = match expand::compile(source, Mode::Feature, &[], lookup) {
        Ok(Compiled { program, expanded }) => (program, expanded),
        Err(diagnostics) => {
            return Analysis {
                diagnostics: diagnostics.iter().map(DiagnosticOut::from).collect(),
                save_diagnostics: Vec::new(),
                output: None,
                parameters: Vec::new(),
                inputs: Vec::new(),
                fields: Vec::new(),
                draft: None,
                outline: None,
                warmup_observations: None,
                reads_from_start: false,
                digest: None,
                calls: Vec::new(),
            };
        }
    };
    let fields = fields(&program);
    let output = output(&program);
    Analysis {
        diagnostics: Vec::new(),
        save_diagnostics: program
            .adjusted_scale_output()
            .iter()
            .map(DiagnosticOut::from)
            .collect(),
        draft: Some(draft(&program, &fields, &output)),
        parameters: program
            .parameters()
            .iter()
            .map(|p| Parameter {
                name: p.name.clone(),
                kind: match p.default {
                    ParamValue::Int(_) => "Int",
                    ParamValue::Number(_) => "Number",
                    ParamValue::Bool(_) => "Bool",
                },
                default: param_json(p.default),
            })
            .collect(),
        inputs: program
            .source()
            .decls
            .iter()
            .map(|d| Input {
                alias: d.alias.clone(),
                interface_id: d.interface.interface_id(),
                primary: d.primary,
            })
            .collect(),
        outline: Some(written_outline(
            outline(&program, program.source().ast.root),
            &expanded,
        )),
        calls: expanded.calls.iter().map(CallOut::from).collect(),
        warmup_observations: Some(warmup_observations(&program)),
        reads_from_start: reads_from_start(&program),
        digest: Some(program.digest().to_owned()),
        output: Some(output),
        fields,
    }
}

/// An outline of the expanded text as an outline of the source as written: the nodes of an
/// expanded call all lie on the call.
pub fn written_outline(mut node: OutlineNode, expanded: &Expanded) -> OutlineNode {
    let span = expanded.written_span(qrp_dsl::Span::new(node.span.start, node.span.end));
    node.span = SpanOut {
        start: span.start,
        end: span.end,
    };
    node.children = node
        .children
        .into_iter()
        .map(|(name, child)| (name, written_outline(child, expanded)))
        .collect();
    node
}

pub fn param_json(value: ParamValue) -> Value {
    match value {
        ParamValue::Int(v) => json!(v),
        ParamValue::Number(v) => json!(v),
        ParamValue::Bool(v) => json!(v),
    }
}

pub fn output(program: &Program) -> Output {
    let ty = program.output_type();
    let ast = &program.source().ast;
    let aggregate = matches!(&ast.nodes[ast.root].kind, NodeKind::Call(f, _) if f.is_aggregate());
    let (scope, group_alias) = match &ty.scope {
        Some(Scope::Market) => ("Market", None),
        Some(Scope::Group(alias)) => ("Group", Some(alias.clone())),
        _ => ("Instrument", None),
    };
    Output {
        scope,
        group_alias,
        kind: if ty.kind == Kind::Condition {
            "condition"
        } else {
            "number"
        },
        unit: ty.unit().map(ToString::to_string),
        type_label: ty.to_string(),
        aggregate,
    }
}

fn fields(program: &Program) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for node in &program.source().ast.nodes {
        if let NodeKind::Field { alias, field } = &node.kind {
            let text = match field {
                Some(field) => format!("{alias}.{field}"),
                None => format!("{alias}.value"),
            };
            if seen.insert(text.clone()) {
                out.push(text);
            }
        }
    }
    out
}

/// The draft: the root function (or the expression's data) and what the output is.
fn draft(program: &Program, fields: &[String], output: &Output) -> Draft {
    let ast = &program.source().ast;
    let data: Vec<&str> = fields
        .iter()
        .map(|f| f.split_once('.').map_or(f.as_str(), |(_, field)| field))
        .collect();
    let data = data.join("・");
    let name = match &ast.nodes[ast.root].kind {
        NodeKind::Call(function, _) => format!("{}（{data}）", function.name()),
        _ => format!("{data}の計算"),
    };
    let scope = match output.scope {
        "Market" => "市場全体の日ごとの値",
        "Group" => "業種ごとの日ごとの値",
        _ => "銘柄ごとの日ごとの値",
    };
    let kind = match (&output.unit, output.kind) {
        (_, "condition") => "条件（true / false）".to_owned(),
        (Some(unit), _) => format!("単位 {unit}"),
        (None, _) => String::new(),
    };
    let mut description = format!("{data}から計算する{scope}。{kind}");
    let params: Vec<String> = program
        .parameters()
        .iter()
        .map(|p| format!("${}={}", p.name, param_json(p.default)))
        .collect();
    if !params.is_empty() {
        description.push_str(&format!("。parameter: {}", params.join(", ")));
    }
    Draft { name, description }
}

fn type_label(ty: &Type) -> String {
    ty.to_string()
}

/// The outline of the expression rooted at `id`.
pub fn outline(program: &Program, id: NodeId) -> OutlineNode {
    let node = &program.source().ast.nodes[id];
    let (kind, label, children): (&'static str, String, Vec<(String, OutlineNode)>) =
        match &node.kind {
            NodeKind::Literal(Literal::Int(v)) => ("literal", v.to_string(), Vec::new()),
            NodeKind::Literal(Literal::Number(v)) => ("literal", format!("{v:?}"), Vec::new()),
            NodeKind::Literal(Literal::Bool(v)) => ("literal", v.to_string(), Vec::new()),
            NodeKind::Timestamp(_) | NodeKind::FirstDay => {
                ("timestamp", "start".to_owned(), Vec::new())
            }
            NodeKind::Param(name) => ("param", format!("${name}"), Vec::new()),
            NodeKind::Field { alias, field } => (
                "field",
                format!("{alias}.{}", field.as_deref().unwrap_or("value")),
                Vec::new(),
            ),
            // A `carry` row read (FX bars only: an outline of a Feature has none).
            NodeKind::Prev { row, back } => {
                let name = &program.source().carries[*row].name;
                let label = if *back == 1 {
                    format!("prev.{name}")
                } else {
                    format!("prev({name}, {back})")
                };
                ("carry", label, Vec::new())
            }
            NodeKind::Carried(row) => (
                "carry",
                program.source().carries[*row].name.clone(),
                Vec::new(),
            ),
            NodeKind::Unary(op, operand) => (
                "unary",
                if *op == UnaryOp::Neg { "-" } else { "!" }.to_owned(),
                vec![(String::new(), outline(program, *operand))],
            ),
            NodeKind::Binary(op, left, right) => (
                "binary",
                op.symbol().to_owned(),
                vec![
                    (String::new(), outline(program, *left)),
                    (String::new(), outline(program, *right)),
                ],
            ),
            NodeKind::Call(function, args) => (
                "call",
                function.name().to_owned(),
                args.iter()
                    .zip(function.params())
                    .filter_map(|(arg, param)| {
                        arg.map(|arg| (param.name.to_owned(), outline(program, arg)))
                    })
                    .collect(),
            ),
        };
    OutlineNode {
        kind,
        label,
        span: SpanOut {
            start: node.span.start,
            end: node.span.end,
        },
        type_label: type_label(program.node_type(id)),
        children,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Analysis with no saved Feature to call.
    fn analyze(source: &str) -> Analysis {
        super::analyze(source, &qrp_dsl::expand::NoFeatures)
    }

    #[test]
    fn a_checked_source_has_type_parameters_draft_and_outline() {
        let analysis =
            analyze("$n:14\ninput primary c: equity_bar\nrolling_mean(pct_change(c.close), $n)");
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let output = analysis.output.unwrap();
        assert_eq!((output.scope, output.kind), ("Instrument", "number"));
        assert_eq!(output.unit.as_deref(), Some("Ratio"));
        assert!(!output.aggregate);
        assert_eq!(analysis.parameters[0].name, "n");
        assert_eq!(analysis.parameters[0].kind, "Int");
        assert_eq!(analysis.parameters[0].default, json!(14));
        assert_eq!(analysis.fields, vec!["c.close"]);
        assert_eq!(analysis.warmup_observations, Some(14));
        assert!(!analysis.reads_from_start);
        let prefix = analyze(
            "input primary c: equity_bar\nwilder_mean(c.close, 14, start=\"2025-01-06T00:00:00Z\")",
        );
        assert!(prefix.diagnostics.is_empty(), "{:?}", prefix.diagnostics);
        assert_eq!(prefix.warmup_observations, Some(0));
        assert!(prefix.reads_from_start);
        let outline = analysis.outline.unwrap();
        assert_eq!(
            (outline.kind, outline.label.as_str()),
            ("call", "rolling_mean")
        );
        assert_eq!(outline.children[0].0, "x");
        assert_eq!(outline.children[1].0, "window");
        assert_eq!(analysis.draft.unwrap().name, "rolling_mean（close）");
        assert_eq!(analysis.digest.unwrap().len(), 64);
    }

    #[test]
    fn errors_are_collected_with_spans_and_save_only_errors_are_separate() {
        let analysis = analyze("input primary c: equity_bar\nc.close + c.volume");
        assert_eq!(analysis.diagnostics[0].code, "DSL_UNIT_MISMATCH");
        assert!(analysis.output.is_none());

        let analysis = analyze("input primary c: equity_bar\nc.adj_close");
        assert!(analysis.diagnostics.is_empty());
        assert_eq!(
            analysis.save_diagnostics[0].code,
            "DSL_ADJUSTED_SCALE_OUTPUT"
        );

        let analysis = analyze("input c: equity_bar\nmean(pct_change(c.close))");
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let output = analysis.output.unwrap();
        assert_eq!(output.scope, "Market");
        assert!(output.aggregate);
    }

    #[test]
    fn every_help_example_checks() {
        for function in crate::help::help().functions {
            let sector = function.example.contains(", s)") || function.example.contains(", s,");
            let source = format!(
                "input primary c: equity_bar\n{}{}",
                if sector { "input s: sector33\n" } else { "" },
                function.example
            );
            let analysis = analyze(&source);
            assert!(
                analysis.diagnostics.is_empty(),
                "{}: {:?}",
                function.name,
                analysis.diagnostics
            );
        }
    }
}
