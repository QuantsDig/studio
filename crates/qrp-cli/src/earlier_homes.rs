//! Why the data may be in a new place: the desktop app could not choose between the homes of earlier names
//! (docs/spec/runtime.md 1.5). The app tells the Service the names of those folders when it starts it
//! (`QUANTSDIG_HOMES_UNDECIDED`, joined by `|`); `GET /api/earlier-homes` says them, for the settings screen.
//!
//! Nothing is read of the folders, and nothing is chosen, moved, written or deleted here: this only repeats
//! what the app said. Only the folders' names are told (not their paths, which hold the person's name).

use serde_json::json;

use crate::http::Response;

type Answer = Result<Response, Response>;

/// What the app sets when it could not choose a home: the folder names, joined by `|` (a name of a folder has none).
pub const ENV: &str = "QUANTSDIG_HOMES_UNDECIDED";

/// The names in `value`, those that are the name of a folder of an earlier name in shape only (letters, digits, `.`, `-`, `_`,
/// up to 100 of them): a value from anywhere else is not shown. At most 20, in the order given.
pub fn names(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split('|')
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 100
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
        .take(20)
        .map(str::to_owned)
        .collect()
}

/// `GET /api/earlier-homes` → `{"undecided": [name, …]}` (empty when the app chose, or has no earlier name to look for).
pub fn route(method: &str, rest: &[&str], value: Option<&str>) -> Answer {
    match (method, rest) {
        ("GET", []) => Ok(Response::json(200, &json!({"undecided": names(value)}))),
        _ => Err(Response::error(404, "NOT_FOUND", "no such API")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_the_app_told_are_said_as_they_are() {
        assert_eq!(
            names(Some("io.github.alice.quantsdig|io.github.bob.qrp")),
            ["io.github.alice.quantsdig", "io.github.bob.qrp"]
        );
    }

    #[test]
    fn nothing_told_is_nothing_said() {
        assert!(names(None).is_empty());
        assert!(names(Some("")).is_empty());
        assert!(names(Some(" | ")).is_empty());
    }

    #[test]
    fn a_value_that_is_not_a_folder_name_is_not_shown() {
        // A path (its separators and the person's name), a line, a tag and a name too long are dropped; the rest stay.
        let long = "a".repeat(101);
        let value = format!(
            "C:\\Users\\someone\\x|/home/someone/x|a b|<b>x</b>|line\nbreak|{long}|io.github.alice.qrp"
        );
        assert_eq!(names(Some(&value)), ["io.github.alice.qrp"]);
    }

    #[test]
    fn at_most_twenty_names_are_said() {
        let value: Vec<String> = (0..30).map(|i| format!("io.github.o{i}.qrp")).collect();
        assert_eq!(names(Some(&value.join("|"))).len(), 20);
    }

    #[test]
    fn the_answer_is_the_list_and_only_get_is_served() {
        let said = route("GET", &[], Some("io.github.alice.qrp")).ok().unwrap();
        assert_eq!(said.status, 200);
        let body: serde_json::Value = serde_json::from_slice(&said.body).unwrap();
        assert_eq!(body, json!({"undecided": ["io.github.alice.qrp"]}));
        let none = route("GET", &[], None).ok().unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&none.body).unwrap(),
            json!({"undecided": []})
        );
        assert_eq!(route("PUT", &[], None).err().unwrap().status, 404);
        assert_eq!(route("GET", &["x"], None).err().unwrap().status, 404);
    }
}
