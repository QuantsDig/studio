//! The "before" of each RunSpec example of docs/spec/cross-check.md lowers and expands to its
//! "definition" exactly: the file is what a person reads, and this test is what keeps it true.

use std::path::{Path, PathBuf};

use qrp_dsl::expand::{FeatureLookup, FeatureSource, Lookup};
use qrp_strategy::Threshold;
use qrp_strategy::script::lower;
use serde_json::Value;

struct Features(Vec<FeatureSource>);

impl FeatureLookup for Features {
    fn find(&self, name: &str, version: Option<u32>) -> Lookup {
        self.0
            .iter()
            .filter(|f| f.name == name && version.is_none_or(|v| f.version == v))
            .max_by_key(|f| f.version)
            .map_or(Lookup::NotFound, |f| Lookup::Found(f.clone()))
    }
}

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/cross-check/runspec")
}

#[test]
fn the_script_and_features_of_each_runspec_expand_to_its_definition() {
    for name in ["1-flat-exit", "2-feature-call", "3-if"] {
        let spec: Value = serde_json::from_str(
            &std::fs::read_to_string(dir().join(format!("{name}.json"))).unwrap(),
        )
        .unwrap();
        let before = &spec["before"];
        let features = Features(
            before["features"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(k, f)| FeatureSource {
                    feature_id: format!("f{k}"),
                    version: f["version"].as_u64().unwrap() as u32,
                    name: f["name"].as_str().unwrap().to_owned(),
                    source: f["source"].as_str().unwrap().to_owned(),
                    snapshots: Vec::new(),
                })
                .collect(),
        );
        let lowered = lower(before["script"].as_str().unwrap()).unwrap();
        let expanded = lowered.definition().expand(&features).unwrap().definition;
        let written = &spec["definition"];
        let text = |key: &str| written[key].as_str().map(str::to_owned);
        assert_eq!(
            Some(expanded.declarations.clone()),
            text("declarations"),
            "{name}"
        );
        assert_eq!(expanded.filter, text("filter"), "{name}");
        assert_eq!(Some(expanded.entry.clone()), text("entry"), "{name}");
        assert_eq!(expanded.selection, text("selection"), "{name}");
        assert_eq!(Some(expanded.exit.clone()), text("exit"), "{name}");
        assert_eq!(expanded.exit1, text("exit1"), "{name}");
        assert_eq!(expanded.exit_signal, text("exit_signal"), "{name}");
        assert_eq!(
            expanded.exit_threshold,
            written["exit_threshold"].as_f64(),
            "{name}"
        );
        assert_eq!(
            expanded.entry_threshold,
            Threshold::Value(written["entry_threshold"].as_f64().unwrap()),
            "{name}"
        );
    }
}
