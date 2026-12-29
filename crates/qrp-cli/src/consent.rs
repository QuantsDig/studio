//! The terms of use and the data handling text, and this machine's consent to them
//! (docs/spec/runtime.md 1.10).
//!
//! The two texts are `docs/legal/terms.md` and `docs/legal/privacy.md`, taken into the binary
//! when it is built. Each starts with a front matter of `document`, `version` and `title`.
//! A consent is a row of `consent.json` in the data root; rows are added and never removed,
//! and the file is sent nowhere. The consent is taken by the installer (its page cannot be
//! passed without agreeing); the Service keeps the record and the texts, and stops nothing
//! for the lack of a row (2026-12-13).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::http::Response;

type Answer = Result<Response, Response>;

/// The file of the consents in the data root.
pub const FILE: &str = "consent.json";

/// Where a file of consents that could not be read is moved when a consent is written.
const UNREADABLE: &str = "consent.unreadable.json";

/// One of the two texts.
pub struct Document {
    pub id: String,
    pub title: String,
    pub version: String,
    /// The text after the front matter (Markdown).
    pub text: String,
    /// The sha256 of `text`, in hex.
    pub sha256: String,
}

static DOCUMENTS: LazyLock<Vec<Document>> = LazyLock::new(|| {
    [
        include_str!("../../../docs/legal/terms.md"),
        include_str!("../../../docs/legal/privacy.md"),
    ]
    .into_iter()
    .map(|source| {
        parse(source)
            .expect("docs/legal: a text has no front matter of document, version and title")
    })
    .collect()
});

/// The texts this binary carries.
pub fn documents() -> &'static [Document] {
    &DOCUMENTS
}

/// A text's front matter (`---`, `key: value` lines, `---`) and what follows it.
fn parse(source: &str) -> Option<Document> {
    let source = source.replace("\r\n", "\n");
    let rest = source.strip_prefix("---\n")?;
    let (front, text) = rest.split_once("\n---\n")?;
    let field = |name: &str| {
        front.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == name && !value.trim().is_empty()).then(|| value.trim().to_owned())
        })
    };
    let text = text.trim_start_matches('\n').to_owned();
    let sha256 = Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some(Document {
        id: field("document")?,
        title: field("title")?,
        version: field("version")?,
        text,
        sha256,
    })
}

fn path(data_root: &Path) -> PathBuf {
    data_root.join(FILE)
}

/// The rows of the file. `None`: there is a file and it is not one of consents.
fn rows(data_root: &Path) -> Option<Vec<Value>> {
    let text = match fs::read_to_string(path(data_root)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let value: Value = serde_json::from_str(&text).ok()?;
    value.get("agreed")?.as_array().cloned()
}

/// The newest row of `document` at `version`.
fn agreed<'a>(rows: &'a [Value], document: &str, version: &str) -> Option<&'a Value> {
    rows.iter().rev().find(|row| {
        row["document"].as_str() == Some(document) && row["version"].as_str() == Some(version)
    })
}

/// The name of the mark the Windows installer leaves when a person agrees on its page, in the
/// folder that holds the home (docs/spec/runtime.md 1.10).
const INSTALLER_MARK: &str = "consent-installer";

/// What a row taken up from the installer's mark carries as `app`.
const INSTALLER_APP: &str = "installer";

/// The versions as the installer's mark holds them: `terms=2026-12-12 privacy=2026-12-12`,
/// one line with no line end (`QDS_CONSENT_VERSIONS` of the installer's template).
fn versions_line() -> String {
    documents()
        .iter()
        .map(|document| format!("{}={}", document.id, document.version))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where the installer's mark is for this data root: beside the home (`<home>/data` is the
/// data root). Only a home the desktop app made (a folder named `home` in the app's data,
/// desktop `home_in`) has one: a home placed elsewhere did not come through the installer.
fn installer_mark(data_root: &Path) -> Option<PathBuf> {
    let home = data_root.parent()?;
    (home.file_name()? == "home").then(|| home.parent().map(|data| data.join(INSTALLER_MARK)))?
}

fn lacking(rows: &[Value]) -> bool {
    documents()
        .iter()
        .any(|document| agreed(rows, &document.id, &document.version).is_none())
}

fn write(data_root: &Path, rows: &[Value]) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(&json!({"agreed": rows}))?;
    fs::create_dir_all(data_root)?;
    crate::home::replace_file(&path(data_root), (text + "\n").as_bytes(), 0o600)
        .map_err(|error| std::io::Error::other(error.to_string()))
}

/// Whether a text has no consent of its present version. A file that is missing or cannot
/// be read is no consent. On Windows the consent a person gave on the installer's page is
/// taken up first, and the mark is kept at what this machine agreed to ([`with_installer`]).
pub fn needed(data_root: &Path) -> bool {
    if cfg!(windows) {
        return with_installer(data_root);
    }
    lacking(&rows(data_root).unwrap_or_default())
}

/// [`needed`], with the installer's mark:
/// - a text that has no row of its present version and that the mark names at that version
///   gets its row (`app` is `installer`): the person agreed to it on the installer's page;
/// - once nothing is needed, the mark is made the present versions, so that the next
///   installer does not ask again for what was agreed to here.
///
/// A mark that cannot be read or written changes nothing: the screen asks, as without it.
fn with_installer(data_root: &Path) -> bool {
    let Some(mark) = installer_mark(data_root) else {
        return lacking(&rows(data_root).unwrap_or_default());
    };
    let marked = fs::read_to_string(&mark).unwrap_or_default();
    // A file that is not one of consents is left to the screen, which keeps it aside.
    let Some(mut rows) = rows(data_root) else {
        return true;
    };
    if lacking(&rows) {
        let at = crate::clock::now_utc();
        let before = rows.len();
        for document in documents() {
            let named = format!("{}={}", document.id, document.version);
            if agreed(&rows, &document.id, &document.version).is_none()
                && marked.split_whitespace().any(|token| token == named)
            {
                rows.push(json!({
                    "document": document.id,
                    "version": document.version,
                    "sha256": document.sha256,
                    "at": at,
                    "app": INSTALLER_APP,
                }));
            }
        }
        if rows.len() > before
            && let Err(error) = write(data_root, &rows)
        {
            eprintln!("qrp service: consent: the installer's consent is not taken up: {error}");
            return true;
        }
    }
    if lacking(&rows) {
        return true;
    }
    let present = versions_line();
    if marked != present
        && let Err(error) = fs::write(&mark, &present)
    {
        eprintln!("qrp service: consent: the installer's mark is not written: {error}");
    }
    false
}

/// The texts and this machine's rows. `needed` is always false: the Service asks for no
/// consent and stops nothing for the lack of one (the installer takes it), so the screen
/// shows no page of its own. `recorded` says whether both texts have a row of their present
/// version.
fn state(data_root: &Path) -> Value {
    let rows = rows(data_root).unwrap_or_default();
    let mut recorded = true;
    let documents: Vec<Value> = documents()
        .iter()
        .map(|document| {
            let row = agreed(&rows, &document.id, &document.version);
            recorded &= row.is_some();
            json!({
                "id": document.id,
                "title": document.title,
                "version": document.version,
                "text": document.text,
                "agreed": row.map(|row| json!({"version": row["version"], "at": row["at"]})),
            })
        })
        .collect();
    json!({"needed": false, "recorded": recorded, "documents": documents})
}

/// `GET /api/consent`.
pub fn read(data_root: &Path) -> Answer {
    // On Windows this takes up what the person agreed to on the installer's page.
    let _ = needed(data_root);
    Ok(Response::json(200, &state(data_root)))
}

/// `POST /api/consent` `{"agree": [{"document", "version"}]}`: a row for each named text
/// that has none of its present version.
pub fn agree(data_root: &Path, body: &Value, app: &str) -> Answer {
    let invalid = |message: &str| Response::error(400, "INVALID_CONSENT", message);
    let asked = body
        .get("agree")
        .and_then(Value::as_array)
        .filter(|asked| !asked.is_empty())
        .ok_or_else(|| invalid("agree must be a list of {document, version}"))?;
    let mut named = Vec::new();
    for item in asked {
        let (Some(id), Some(version)) = (item["document"].as_str(), item["version"].as_str())
        else {
            return Err(invalid("agree must be a list of {document, version}"));
        };
        let document = documents()
            .iter()
            .find(|document| document.id == id)
            .ok_or_else(|| invalid("no such document"))?;
        if document.version != version {
            return Err(Response::error(
                409,
                "CONSENT_VERSION",
                "文書の版が変わっています。画面を読み込み直して、今の版を読んでから同意してください",
            ));
        }
        named.push(document);
    }
    let internal = |error: &dyn std::fmt::Display| {
        eprintln!("qrp service: consent: {error}");
        Response::error(500, "INTERNAL", "the Service failed; see logs/service.log")
    };
    let mut rows = match rows(data_root) {
        Some(rows) => rows,
        None => {
            // Not a file of consents: kept under another name, never deleted.
            fs::rename(path(data_root), data_root.join(UNREADABLE)).map_err(|e| internal(&e))?;
            Vec::new()
        }
    };
    let at = crate::clock::now_utc();
    let before = rows.len();
    for document in named {
        if agreed(&rows, &document.id, &document.version).is_none() {
            rows.push(json!({
                "document": document.id,
                "version": document.version,
                "sha256": document.sha256,
                "at": at,
                "app": app,
            }));
        }
    }
    if rows.len() > before {
        write(data_root, &rows).map_err(|e| internal(&e))?;
    }
    read(data_root)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Writes the consent a test starts from: a row of the present version of each text.
    pub fn agree_all(data_root: &Path) {
        let asked: Vec<Value> = documents()
            .iter()
            .map(|d| json!({"document": d.id, "version": d.version}))
            .collect();
        agree(data_root, &json!({"agree": asked}), "t")
            .unwrap_or_else(|_| panic!("the consent of a test is written"));
    }

    fn body(answer: Answer) -> Value {
        let response = answer.unwrap_or_else(|response| response);
        serde_json::from_slice(&response.body).unwrap()
    }

    fn code(answer: Answer) -> (u16, String) {
        let response = answer.unwrap_or_else(|response| response);
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        (
            response.status,
            body["error"]["code"].as_str().unwrap_or("").to_owned(),
        )
    }

    #[test]
    fn the_two_texts_are_carried_with_their_front_matter() {
        let ids: Vec<&str> = documents().iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["terms", "privacy"]);
        for document in documents() {
            assert!(!document.title.is_empty());
            // A date, with `.2` and so on for a second text of one day.
            let date = document.version.split('.').next().unwrap();
            assert!(
                qrp_data::Date::parse(date).is_some(),
                "{}",
                document.version
            );
            assert!(
                document.text.starts_with("# "),
                "the text starts at its heading"
            );
            assert!(!document.text.contains("\n---\n"));
            assert_eq!(document.sha256.len(), 64);
        }
    }

    #[test]
    fn a_consent_is_recorded_once_both_texts_have_a_row_of_their_version() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(needed(root));
        let state = body(read(root));
        assert_eq!(state["needed"], false, "the Service asks for none");
        assert_eq!(state["recorded"], false);
        assert_eq!(state["documents"][0]["agreed"], Value::Null);
        assert_eq!(state["documents"][0]["text"], documents()[0].text);

        let terms = &documents()[0];
        let one = json!({"agree": [{"document": terms.id, "version": terms.version}]});
        let state = body(agree(root, &one, "b1"));
        assert_eq!(state["recorded"], false, "the other text has no row yet");
        assert_eq!(state["documents"][0]["agreed"]["version"], terms.version);
        assert!(needed(root));

        agree_all(root);
        assert!(!needed(root));
        // A row each, and none added for a text that has one.
        agree_all(root);
        let saved: Value = serde_json::from_str(&fs::read_to_string(path(root)).unwrap()).unwrap();
        let rows = saved["agreed"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["app"], "b1");
        assert_eq!(rows[0]["sha256"], terms.sha256);
        assert!(crate::clock::parse_utc_timestamp(rows[0]["at"].as_str().unwrap()).is_some());
    }

    #[test]
    fn a_row_of_another_version_is_kept_and_is_not_a_consent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old: Vec<Value> = documents()
            .iter()
            .map(|d| json!({"document": d.id, "version": "2000-01-01", "sha256": "", "at": "2000-01-01T00:00:00Z", "app": "old"}))
            .collect();
        fs::write(path(root), json!({"agreed": old}).to_string()).unwrap();
        assert!(needed(root));
        agree_all(root);
        assert!(!needed(root));
        let saved: Value = serde_json::from_str(&fs::read_to_string(path(root)).unwrap()).unwrap();
        assert_eq!(saved["agreed"].as_array().unwrap().len(), 4);
        assert_eq!(saved["agreed"][0]["app"], "old");
    }

    #[test]
    fn a_consent_is_taken_only_for_the_present_version() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let terms = &documents()[0];
        let old = json!({"agree": [{"document": terms.id, "version": "2000-01-01"}]});
        assert_eq!(
            code(agree(root, &old, "t")),
            (409, "CONSENT_VERSION".to_owned())
        );
        for wrong in [
            json!({}),
            json!({"agree": []}),
            json!({"agree": [{"document": "terms"}]}),
            json!({"agree": [{"document": "other", "version": "1"}]}),
        ] {
            assert_eq!(
                code(agree(root, &wrong, "t")),
                (400, "INVALID_CONSENT".to_owned())
            );
        }
        assert!(!path(root).exists(), "a refused consent writes nothing");
    }

    #[test]
    fn a_file_that_cannot_be_read_is_no_consent_and_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(path(root), "not json").unwrap();
        assert!(needed(root));
        agree_all(root);
        assert!(!needed(root));
        assert_eq!(
            fs::read_to_string(root.join(UNREADABLE)).unwrap(),
            "not json"
        );
    }

    /// A data root as the Service has it (`<home>/data`), and where the installer's mark is.
    fn home() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("home").join("data");
        fs::create_dir_all(&root).unwrap();
        let mark = dir.path().join(INSTALLER_MARK);
        (dir, root, mark)
    }

    #[test]
    fn the_consent_given_on_the_installers_page_is_taken_up() {
        let (_dir, root, mark) = home();
        assert!(with_installer(&root), "no mark: the screen asks");
        assert!(!path(&root).exists() && !mark.exists());

        fs::write(&mark, versions_line()).unwrap();
        assert!(!with_installer(&root));
        let saved: Value = serde_json::from_str(&fs::read_to_string(path(&root)).unwrap()).unwrap();
        let rows = saved["agreed"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for (row, document) in rows.iter().zip(documents()) {
            assert_eq!(row["document"], document.id);
            assert_eq!(row["version"], document.version);
            assert_eq!(row["sha256"], document.sha256);
            assert_eq!(row["app"], "installer");
        }
        // Nothing is added the next time.
        assert!(!with_installer(&root));
        let again: Value = serde_json::from_str(&fs::read_to_string(path(&root)).unwrap()).unwrap();
        assert_eq!(again, saved);
    }

    #[test]
    fn a_mark_of_other_versions_is_no_consent_to_the_present_ones() {
        let (_dir, root, mark) = home();
        let terms = &documents()[0];
        // Agreed on the installer's page to the terms of now and to a data handling text of before.
        fs::write(&mark, format!("terms={} privacy=2000-01-01", terms.version)).unwrap();
        assert!(with_installer(&root));
        let saved: Value = serde_json::from_str(&fs::read_to_string(path(&root)).unwrap()).unwrap();
        assert_eq!(saved["agreed"].as_array().unwrap().len(), 1);
        assert_eq!(saved["agreed"][0]["document"], terms.id);
        // The mark stays as the installer left it until nothing is needed.
        assert!(fs::read_to_string(&mark).unwrap().ends_with("2000-01-01"));
        // Not a line of versions at all.
        fs::write(&mark, "terms privacy = 2026").unwrap();
        fs::remove_file(path(&root)).unwrap();
        assert!(with_installer(&root));
        assert!(!path(&root).exists());
    }

    #[test]
    fn the_mark_follows_a_consent_given_on_the_screen() {
        let (_dir, root, mark) = home();
        fs::write(&mark, "terms=2000-01-01 privacy=2000-01-01").unwrap();
        assert!(with_installer(&root));
        agree_all(&root);
        assert!(!with_installer(&root));
        // The next installer finds the present versions and does not ask again.
        assert_eq!(fs::read_to_string(&mark).unwrap(), versions_line());
        let saved: Value = serde_json::from_str(&fs::read_to_string(path(&root)).unwrap()).unwrap();
        assert!(
            saved["agreed"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["app"] == "t")
        );
    }

    #[test]
    fn a_file_that_is_not_one_of_consents_is_not_written_over_from_the_mark() {
        let (_dir, root, mark) = home();
        fs::write(&mark, versions_line()).unwrap();
        fs::write(path(&root), "not json").unwrap();
        assert!(with_installer(&root));
        assert_eq!(fs::read_to_string(path(&root)).unwrap(), "not json");
    }

    #[test]
    fn a_home_the_app_did_not_make_has_no_mark() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("elsewhere").join("data");
        fs::create_dir_all(&root).unwrap();
        fs::write(dir.path().join(INSTALLER_MARK), versions_line()).unwrap();
        assert!(with_installer(&root));
        agree_all(&root);
        fs::remove_file(dir.path().join(INSTALLER_MARK)).unwrap();
        assert!(!with_installer(&root));
        assert!(!dir.path().join(INSTALLER_MARK).exists());
    }
}
