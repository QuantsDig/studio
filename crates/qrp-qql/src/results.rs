//! The ids of a query and of its runs (docs/spec/qql.md §5). A run's result is not kept:
//! the history line has the query, Settings and digest, and the result is run again from it
//! when a page, a chart or a window asks (2026-10-31 ユーザー決定).

use sha2::{Digest, Sha256};

/// A query id or a run id: a SHA-256 in lowercase hex.
pub fn is_query_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The id of a run of `query_id` finished at `millis` (Unix milliseconds) with the result
/// `result_digest`.
pub fn run_id(query_id: &str, millis: u64, result_digest: &str) -> String {
    crate::query::hex(&Sha256::digest(
        format!("{query_id}\n{millis}\n{result_digest}").as_bytes(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_id_differs_by_time_and_is_a_hex_id() {
        let query = "a".repeat(64);
        let (first, second) = (run_id(&query, 1, "d1"), run_id(&query, 2, "d2"));
        assert_ne!(first, second);
        assert!(is_query_id(&first));
        assert!(!is_query_id("../history"));
    }
}
