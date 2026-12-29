//! The 部品 (part) library's HTTP API (docs/spec/strategy.md 部品, runtime.md §1.2): fragments of
//! a Strategy script — parameters, variables and the names they export — that a script `use`s.
//! A part is saved append-only under `data_root/parts/`; a script calls its exports like the
//! saved Features' (`use boll(s, N=$w) as bb` … `bb.breakout`).

use std::path::Path;

use qrp_dsl::expand::{self, FeatureLookup};
use qrp_dsl::{Diagnostic, Mode, PositionTypes, Program, Span};
use qrp_feature::parts::{self, Compiled, NewPart, PartStore};
use qrp_feature::{DiagnosticOut, Library, StoreError};
use serde_json::{Value, json};

use crate::clock;
use crate::error::Error;
use crate::features::internal;
use crate::http::Response;

type Answer = Result<Response, Response>;

pub fn route(data_root: &Path, method: &str, segments: &[&str], body: &Value) -> Option<Answer> {
    Some(match (method, segments) {
        ("GET", []) => list(data_root),
        ("POST", []) => save(data_root, body),
        ("POST", ["analyze"]) => analyze(data_root, body),
        ("POST", [id, "versions", version, "hide"]) => hide(data_root, id, version),
        _ => return None,
    })
}

fn bad(code: &str, message: &str) -> Response {
    Response::error(400, code, message)
}

fn store_error(error: StoreError) -> Response {
    match error {
        StoreError::NotFound => {
            Response::error(404, "PART_NOT_FOUND", "指定した部品の版はありません")
        }
        other => internal(Error::Op(other.to_string())),
    }
}

fn library(data_root: &Path) -> Result<Library, Response> {
    Library::load(data_root).map_err(store_error)
}

/// `GET /api/parts`: every part with every version (hidden ones flagged), and what each
/// version exports.
fn list(data_root: &Path) -> Answer {
    let listed = PartStore::new(data_root).list().map_err(store_error)?;
    let parts: Vec<Value> = listed
        .iter()
        .map(|part| {
            let versions: Vec<Value> = part
                .versions
                .iter()
                .map(|v| {
                    let mut out = json!(v);
                    out["exports"] = match parts::compile(&v.source) {
                        Ok(compiled) => exports_json(&compiled),
                        Err(_) => json!([]),
                    };
                    out
                })
                .collect();
            json!({"part_id": part.part_id, "versions": versions})
        })
        .collect();
    Ok(Response::json(200, &json!({ "parts": parts })))
}

fn exports_json(compiled: &Compiled) -> Value {
    json!(
        compiled
            .exports
            .iter()
            .map(|e| json!({
                "name": e.name,
                "reads_position": e.reads_position,
                "parameters": e.parameters,
                "snapshots": e.snapshots,
            }))
            .collect::<Vec<_>>()
    )
}

/// The input line's alias when it is `input primary <alias>: equity_bar` (what a probe can
/// import as the Strategy's primary).
fn equity_alias(compiled: &Compiled) -> Option<String> {
    let line = compiled.inputs.first()?;
    let (head, interface) = line.split_once(':')?;
    let interface = interface.split_whitespace().next()?;
    let alias = head.split_whitespace().last()?;
    (interface == "equity_bar" && head.split_whitespace().next() == Some("input"))
        .then(|| alias.to_owned())
}

/// Every refusal the part's source earns: it reads, the exports that do not read the position
/// are Features that check, and the ones that do read it check as a role that may.
fn diagnostics(source: &str, lookup: &dyn FeatureLookup) -> (Option<Compiled>, Vec<Diagnostic>) {
    let compiled = match parts::compile(source) {
        Ok(compiled) => compiled,
        Err(found) => return (None, found),
    };
    let mut found = parts::check_market_exports(&compiled, lookup);
    if let Some(alias) = equity_alias(&compiled) {
        for export in compiled.exports.iter().filter(|e| e.reads_position) {
            let mut text = String::new();
            for line in &compiled.parameters {
                let name = line
                    .trim_start_matches('$')
                    .split(':')
                    .next()
                    .unwrap_or_default()
                    .trim();
                if export.parameters.iter().any(|p| p == name) {
                    text.push_str(line);
                    text.push('\n');
                }
            }
            text.push_str(&format!(
                "import primary jquants.equity.daily as {alias}\n{}",
                export.expression
            ));
            // The part's snapshots the export reads, typed as the Strategy that calls it would
            // declare them (the type of each expression, in the unit a snapshot may have).
            let mut types = PositionTypes::default();
            let mut snapshot_found = Vec::new();
            for name in &export.snapshots {
                let Some(snapshot) = compiled.snapshots.iter().find(|s| s.name == *name) else {
                    continue;
                };
                let mut probe = String::new();
                for line in &compiled.parameters {
                    let parameter = line
                        .trim_start_matches('$')
                        .split(':')
                        .next()
                        .unwrap_or_default()
                        .trim();
                    if snapshot.parameters.iter().any(|p| p == parameter) {
                        probe.push_str(line);
                        probe.push('\n');
                    }
                }
                probe.push_str(&format!(
                    "import primary jquants.equity.daily as {alias}\n{}",
                    snapshot.expression
                ));
                let ty = match expand::expand(&probe, Mode::Strategy, lookup)
                    .map_err(|_| ())
                    .and_then(|e| {
                        Program::compile_shared(&e.text, Mode::Strategy, &[]).map_err(|_| ())
                    }) {
                    Ok(program) => {
                        let ty = program.output_type().clone();
                        if !qrp_strategy::snapshot_type_allowed(&ty) {
                            snapshot_found.push(Diagnostic::new(
                                "STRATEGY_SNAPSHOT_TYPE",
                                format!(
                                    "snapshot `{name}` は銘柄ごとの数値で、単位は Price<JPY>・AdjustedPrice<JPY>・Ratio・Int・PercentileRank のどれかにします（{ty}）"
                                ),
                                Span::new(0, 0),
                            ));
                        }
                        ty
                    }
                    // The Feature check above has said why.
                    Err(()) => qrp_dsl::Type::unknown(),
                };
                types.snapshots.push((name.clone(), ty));
            }
            found.extend(snapshot_found);
            let outcome = expand::expand(&text, Mode::Strategy, lookup).and_then(|expanded| {
                Program::compile_position(&expanded.text, &[], &types)
                    .map(|_| ())
                    .map_err(|ds| ds.into_iter().map(|d| expanded.locate(d)).collect())
            });
            if let Err(ds) = outcome {
                for d in ds {
                    found.push(Diagnostic::new(
                        d.code,
                        format!("`{}` の中: {}", export.name, d.message),
                        Span::new(0, 0),
                    ));
                }
            }
        }
    }
    (Some(compiled), found)
}

/// `POST /api/parts/analyze` `{"source"}`: the diagnostics of a part's source, its parameters,
/// inputs and exports.
fn analyze(data_root: &Path, body: &Value) -> Answer {
    let source = body["source"]
        .as_str()
        .ok_or_else(|| bad("INVALID_SOURCE", "source は文字列です"))?;
    let library = library(data_root)?;
    let (compiled, found) = diagnostics(source, &library);
    let diagnostics: Vec<DiagnosticOut> = found.iter().map(DiagnosticOut::from).collect();
    Ok(Response::json(
        200,
        &json!({
            "diagnostics": diagnostics,
            "parameters": compiled.as_ref().map_or_else(Vec::new, |c| c.parameters.clone()),
            "inputs": compiled.as_ref().map_or_else(Vec::new, |c| c.inputs.clone()),
            "exports": compiled.as_ref().map_or_else(|| json!([]), exports_json),
        }),
    ))
}

/// `POST /api/parts` `{"part_id"?, "name", "description", "source", "human_confirmed": true}`:
/// appends a version (a new part without `part_id`). The name is the part's identity: a script
/// writes `use <name>`, so a later version keeps it.
pub(crate) fn save(data_root: &Path, body: &Value) -> Answer {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    write(data_root, body)
}

/// The checks of a save, and the save.
fn write(data_root: &Path, body: &Value) -> Answer {
    let text = |name: &str| body[name].as_str().unwrap_or_default().trim();
    let (name, description) = (text("name"), text("description"));
    let source = body["source"].as_str().unwrap_or_default();
    if !parts::is_part_name(name) {
        return Err(bad(
            "INVALID_PART",
            "部品の名前は英数字と `_` で書き（数字で始めず、`__` を含めず、`_` で終えない）、式から `use 名前` と呼びます",
        ));
    }
    if qrp_dsl::Function::from_name(name).is_some() {
        return Err(bad(
            "PART_NAME_TAKEN",
            "この名前は組込み関数の名前です。別の名前にしてください",
        ));
    }
    let part_id = match &body["part_id"] {
        Value::Null => None,
        Value::String(id) => Some(id.as_str()),
        _ => return Err(bad("INVALID_PART", "part_id は文字列です")),
    };
    let store = PartStore::new(data_root);
    let existing = store.list().map_err(store_error)?;
    if let Some(other) = existing
        .iter()
        .find(|p| Some(p.part_id.as_str()) != part_id && p.versions.iter().any(|v| v.name == name))
    {
        return Err(bad(
            "PART_NAME_TAKEN",
            &format!(
                "この名前は別の部品（{}）が使っています。`use` で呼べなくなるため、別の名前にしてください",
                other.part_id
            ),
        ));
    }
    if let Some(id) = part_id {
        let Some(part) = existing.iter().find(|p| p.part_id == id) else {
            return Err(store_error(StoreError::NotFound));
        };
        if part.versions.iter().any(|v| v.name != name) {
            return Err(bad(
                "PART_NAME_CHANGED",
                "部品の名前は版が変わっても同じです（`use 名前` で呼ばれているため）。別の名前にするなら新しい部品として保存してください",
            ));
        }
    }
    let library = library(data_root)?;
    let (_, found) = diagnostics(source, &library);
    if let Some(first) = found.first() {
        return Err(bad(first.code, &first.message));
    }
    let saved = store
        .save(
            part_id,
            &NewPart {
                name,
                description,
                source,
                saved_at: &clock::now_utc(),
            },
        )
        .map_err(store_error)?;
    Ok(Response::json(
        200,
        &json!({"part_id": saved.part_id, "version": saved.version}),
    ))
}

/// `POST /api/parts/{id}/versions/{version}/hide` `{}`: hides one version (not a deletion): a
/// call that omits the version skips it, one that names it still reads it.
fn hide(data_root: &Path, id: &str, version: &str) -> Answer {
    let version: u32 = version
        .parse()
        .map_err(|_| store_error(StoreError::NotFound))?;
    let hidden = PartStore::new(data_root)
        .hide(id, version)
        .map_err(store_error)?;
    Ok(Response::json(
        200,
        &json!({"part_id": hidden.part_id, "version": hidden.version, "hidden": true}),
    ))
}

/// The parts a script `use`s as the analysis tells them: the part, the alias, the version the
/// line names (`null`: the latest that is not hidden) and the version it resolves to now
/// (`null`: the part or version is not saved), with where the line is written.
pub(crate) fn uses_json(data_root: &Path, lowered: &qrp_strategy::script::Lowered) -> Vec<Value> {
    let saved = PartStore::new(data_root).list().unwrap_or_default();
    lowered
        .part_uses
        .iter()
        .map(|used| {
            let versions = saved
                .iter()
                .find(|p| p.versions.iter().any(|v| v.name == used.name))
                .map(|p| p.versions.as_slice())
                .unwrap_or_default();
            let resolved = match used.version {
                Some(wanted) => versions.iter().find(|v| v.version == wanted),
                None => versions.iter().rev().find(|v| !v.hidden),
            };
            json!({
                "name": used.name,
                "prefix": used.prefix,
                "version": used.version,
                "resolved_version": resolved.map(|v| v.version),
                "span": {"start": used.span.start, "end": used.span.end},
            })
        })
        .collect()
}
