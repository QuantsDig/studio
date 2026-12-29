//! The name people see (docs/spec/runtime.md §0). The screen has the same two in
//! `frontend/src/brand.ts`.
//!
//! Inside the code, the Spec and the logs the project is still "QRP" (crate names, the home
//! `~/.qrp-rs`, `QRP_*` variables of development, the magic of stored files). What a person
//! reads (a message of the API, a notification, what an AI is told to call the product)
//! says [`NAME`] or [`SHORT`], and the test below fails when "QRP" is left in such a text.

/// The product's name.
pub const NAME: &str = "Quants Dig Studio";
/// Its short form, for narrow places and after the first mention. Never "Quants Studio".
pub const SHORT: &str = "QuantsDig";

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }

    /// No line of code of any crate says "QRP" outside the names that stay: comments, the
    /// `QRP_*` variables and the magic of stored files (`QRPSEAL1` and the like).
    #[test]
    fn the_old_name_is_in_no_text_a_person_reads() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut files = Vec::new();
        for entry in std::fs::read_dir(crates).unwrap() {
            let src = entry.unwrap().path().join("src");
            if src.is_dir() {
                sources(&src, &mut files);
            }
        }
        assert!(files.len() > 100, "the crates' sources were not found");
        // Written apart so that this file passes its own test.
        let old = ["Q", "R", "P"].concat();
        let kept = ["_", "SEAL", "STAT", "BNCH"];
        let mut left = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for (n, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                let stays = |at: usize| kept.iter().any(|k| line[at + old.len()..].starts_with(k));
                if line.match_indices(&old).any(|(at, _)| !stays(at)) {
                    left.push(format!("{}:{}: {}", file.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(
            left.is_empty(),
            "the old name is left in:\n{}",
            left.join("\n")
        );
    }
}
