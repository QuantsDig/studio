//! Features (docs/spec/feature.md): saved definitions in the data root, the editor's
//! analysis and Help, and Feature Preview over the published view. Checking and
//! evaluation are `qrp-dsl`'s; this crate adds no second evaluator.

// No unsafe code in the computation (docs/spec/verification.md §1.1).
#![forbid(unsafe_code)]

mod analyze;
mod help;
mod help_en;
mod library;
pub mod parts;
mod preview;
mod store;

pub use analyze::{
    Analysis, CallOut, DiagnosticOut, Draft, Input, OutlineNode, Output, Parameter, SpanOut,
    analyze, outline, output, param_json, written_outline,
};
pub use help::{FieldHelp, FunctionHelp, Help, InterfaceHelp, Lang, ParamHelp, help, help_in};
pub use library::Library;
pub use preview::{
    Evidence, GroupChoice, InstrumentChoice, Member, Point, Preview, PreviewContext, PreviewError,
    PreviewRequest, RangeHint, Target, context, decision_time, evidence, preview,
};
pub use store::{Feature, FeatureStore, NewVersion, StoreError, Version};

use qrp_dsl::expand::{self, Compiled, FeatureLookup};
use qrp_dsl::{Mode, ParamValue};

/// Checks a Feature source (its Feature calls expanded) with Preview parameter values. A
/// refusal carries the first diagnostic as the error (the editor shows all of them from
/// [`analyze`]).
pub fn compile(
    source: &str,
    values: &[(String, ParamValue)],
    lookup: &dyn FeatureLookup,
) -> Result<Compiled, PreviewError> {
    let values: Vec<(&str, ParamValue)> = values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    expand::compile(source, Mode::Feature, &values, lookup).map_err(|diagnostics| {
        let first = &diagnostics[0];
        PreviewError {
            code: first.code,
            message: first.message.clone(),
        }
    })
}

/// Checks a saved version's source with the current checker (feature.md §2.1 既定):
/// a source that no longer checks is refused as `FEATURE_DEFINITION_INVALID`.
pub fn compile_saved(
    saved: &Version,
    values: &[(String, ParamValue)],
    lookup: &dyn FeatureLookup,
) -> Result<Compiled, PreviewError> {
    if let Err(diagnostics) = expand::compile(&saved.source, Mode::Feature, &[], lookup) {
        return Err(PreviewError {
            code: "FEATURE_DEFINITION_INVALID",
            message: format!(
                "保存した計算式が現在の検査を通りません（{}: {}）",
                diagnostics[0].code, diagnostics[0].message
            ),
        });
    }
    compile(&saved.source, values, lookup)
}
