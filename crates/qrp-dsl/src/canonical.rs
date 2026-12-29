//! The canonical form of a source and its digest (docs/spec/feature.md §2.1).
//!
//! One line per parameter (`$name:value`), one per declaration, then the expression with
//! every binary operation parenthesized, every function argument positional (omitted
//! optional arguments written out), bare group-key aliases as `alias.value`, and
//! timestamps in UTC. Parameter references stay references, so parameter values do not
//! change the digest.

use std::fmt::Write;

use sha2::{Digest, Sha256};

use crate::syntax::{Ast, Interface, Literal, Mode, NodeId, NodeKind, ParamValue, Source, UnaryOp};

pub(crate) fn canonical_text(source: &Source) -> String {
    let mut out = String::new();
    for param in &source.params {
        let value = match param.default {
            ParamValue::Int(v) => v.to_string(),
            ParamValue::Number(v) => number(v),
            ParamValue::Bool(v) => v.to_string(),
        };
        writeln!(out, "${}:{value}", param.name).unwrap();
    }
    for decl in &source.decls {
        let primary = if decl.primary { "primary " } else { "" };
        match source.mode {
            Mode::Feature => writeln!(
                out,
                "input {primary}{}: {}{}",
                decl.alias,
                decl.interface.interface_id(),
                decl.restriction
                    .text()
                    .map(|clauses| format!(" {clauses}"))
                    .unwrap_or_default()
            ),
            Mode::Strategy => writeln!(
                out,
                "import {primary}{} as {}{}",
                match &decl.alt {
                    Some(alt) => format!(
                        "alt {}{} max_age {}",
                        alt.relation,
                        match (&alt.key, alt.by_jp_code) {
                            (Some(key), _) => format!(" key {key}"),
                            (None, true) => " by jp_code".to_owned(),
                            (None, false) => String::new(),
                        },
                        alt.max_age.text()
                    ),
                    None => decl.interface.asset_id().to_owned(),
                },
                decl.alias,
                decl.restriction
                    .text()
                    .map(|clauses| format!(" {clauses}"))
                    .unwrap_or_default()
            ),
        }
        .unwrap();
    }
    // The rows carried from bar to bar, as written: a source without one has the text it
    // always had.
    for row in &source.carries {
        write!(out, "carry {} = ", row.name).unwrap();
        expression(source, &source.ast, row.root, &mut out);
        out.push_str(" from ");
        expression(source, &source.ast, row.from, &mut out);
        out.push('\n');
    }
    expression(source, &source.ast, source.ast.root, &mut out);
    out
}

pub(crate) fn digest(canonical: &str) -> String {
    Sha256::digest(canonical.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            write!(hex, "{byte:02x}").unwrap();
            hex
        })
}

fn number(value: f64) -> String {
    format!("{value:?}")
}

fn timestamp(micros: i64) -> String {
    let seconds = micros.div_euclid(1_000_000);
    let fraction = micros.rem_euclid(1_000_000);
    let day = qrp_data::Date(seconds.div_euclid(86_400) as i32);
    let second_of_day = seconds.rem_euclid(86_400);
    let (h, m, s) = (
        second_of_day / 3600,
        second_of_day / 60 % 60,
        second_of_day % 60,
    );
    if fraction == 0 {
        format!("\"{day}T{h:02}:{m:02}:{s:02}Z\"")
    } else {
        format!("\"{day}T{h:02}:{m:02}:{s:02}.{fraction:06}Z\"")
    }
}

fn expression(source: &Source, ast: &Ast, id: NodeId, out: &mut String) {
    match &ast.nodes[id].kind {
        NodeKind::Literal(Literal::Int(v)) => write!(out, "{v}").unwrap(),
        NodeKind::Literal(Literal::Number(v)) => out.push_str(&number(*v)),
        NodeKind::Literal(Literal::Bool(v)) => write!(out, "{v}").unwrap(),
        NodeKind::Timestamp(micros) => out.push_str(&timestamp(*micros)),
        NodeKind::FirstDay => out.push_str("first"),
        NodeKind::Param(name) => write!(out, "${name}").unwrap(),
        NodeKind::Prev { row, back: 1 } => {
            write!(out, "prev.{}", source.carries[*row].name).unwrap()
        }
        NodeKind::Prev { row, back } => {
            write!(out, "prev({}, {back})", source.carries[*row].name).unwrap()
        }
        NodeKind::Carried(row) => out.push_str(&source.carries[*row].name),
        NodeKind::Field { alias, field } => {
            let sector = source
                .decls
                .iter()
                .any(|d| d.alias == *alias && d.interface == Interface::Sector33);
            match field {
                Some(field) => write!(out, "{alias}.{field}").unwrap(),
                None if sector => write!(out, "{alias}.value").unwrap(),
                None => out.push_str(alias),
            }
        }
        NodeKind::Unary(op, operand) => {
            out.push_str(if *op == UnaryOp::Neg { "-(" } else { "!(" });
            expression(source, ast, *operand, out);
            out.push(')');
        }
        NodeKind::Binary(op, left, right) => {
            out.push('(');
            expression(source, ast, *left, out);
            write!(out, " {} ", op.symbol()).unwrap();
            expression(source, ast, *right, out);
            out.push(')');
        }
        NodeKind::Call(function, args) => {
            out.push_str(function.name());
            out.push('(');
            for (i, (arg, param)) in args.iter().zip(function.params()).enumerate() {
                // `value_when`'s `nth` came after the other expressions' forms were fixed:
                // omitted, it is not written, so their text and digests stay what they were.
                // `rolling_std`'s `ddof` likewise.
                if arg.is_none()
                    && matches!(
                        (function, i),
                        (crate::functions::Function::ValueWhen, 3)
                            | (crate::functions::Function::RollingStd, 2)
                    )
                {
                    continue;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                match arg {
                    Some(arg) => expression(source, ast, *arg, out),
                    None => write!(out, "{}", param.default.expect("omitted optional argument"))
                        .unwrap(),
                }
            }
            out.push(')');
        }
    }
}
