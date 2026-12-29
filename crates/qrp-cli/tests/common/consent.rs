//! The consent a test starts from (docs/spec/runtime.md 1.10): the Service answers almost
//! nothing and the MCP tools refuse until the data root has a row of the present version of
//! `docs/legal/terms.md` and `docs/legal/privacy.md`. There is no switch that skips it, so a
//! test's home is made with the rows written.

use std::fs;
use std::path::Path;

/// A temporary directory whose `home/data` has the consent to both texts.
pub fn agreed_home() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    agree(&dir.path().join("home/data"));
    dir
}

/// Writes the rows of the present versions into `data_root`.
pub fn agree(data_root: &Path) {
    let legal = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/legal");
    let rows: Vec<serde_json::Value> = ["terms", "privacy"]
        .into_iter()
        .map(|document| {
            let text = fs::read_to_string(legal.join(format!("{document}.md"))).unwrap();
            let version = text
                .lines()
                .find_map(|line| line.strip_prefix("version:"))
                .unwrap()
                .trim()
                .to_owned();
            serde_json::json!({"document": document, "version": version, "sha256": "",
                "at": "2026-01-01T00:00:00Z", "app": "test"})
        })
        .collect();
    fs::create_dir_all(data_root).unwrap();
    let body = serde_json::json!({"agreed": rows}).to_string();
    fs::write(data_root.join("consent.json"), body).unwrap();
}
