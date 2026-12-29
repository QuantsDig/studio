//! The skills this server hands to a client (MCP's Skills extension,
//! `io.modelcontextprotocol/skills`; runtime.md §1.3): how to write a query, in texts a client
//! loads when the work calls for them, instead of in every tool's description.
//!
//! A skill is one `SKILL.md` of docs/skills, kept in the binary. There are no scripts and no
//! other files, so nothing here runs anything: the texts name this server's own tools, or (for
//! `provider-build`) the files of the kit a dist carries (scripts/provider-kit.mjs).

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The extension's name in `capabilities.extensions`.
pub const EXTENSION: &str = "io.modelcontextprotocol/skills";

/// Every skill: its name (the directory in docs/skills, and the `name` of its frontmatter)
/// and its `SKILL.md`.
const SKILLS: [(&str, &str); 7] = [
    (
        "qql-start",
        include_str!("../../../docs/skills/qql-start/SKILL.md"),
    ),
    (
        "qql-search",
        include_str!("../../../docs/skills/qql-search/SKILL.md"),
    ),
    (
        "qql-strategy-testing",
        include_str!("../../../docs/skills/qql-strategy-testing/SKILL.md"),
    ),
    (
        "qql-fx",
        include_str!("../../../docs/skills/qql-fx/SKILL.md"),
    ),
    (
        "provider-build",
        include_str!("../../../docs/skills/provider-build/SKILL.md"),
    ),
    (
        "strategy-edit",
        include_str!("../../../docs/skills/strategy-edit/SKILL.md"),
    ),
    (
        "pine-port",
        include_str!("../../../docs/skills/pine-port/SKILL.md"),
    ),
];

/// The names of the skills, in the order listed.
pub fn names() -> Vec<&'static str> {
    SKILLS.iter().map(|(name, _)| *name).collect()
}

/// The `SKILL.md` of the skill named `name`: for a client that does not load skills, the
/// same text through a tool (`qql_examples` with `skill`).
pub fn named(name: &str) -> Option<&'static str> {
    SKILLS
        .iter()
        .find(|(skill, _)| *skill == name)
        .map(|(_, text)| *text)
}

fn uri(name: &str) -> String {
    format!("skill://{name}/SKILL.md")
}

/// The text of the skill at `uri`, if this server has it.
fn text(wanted: &str) -> Option<&'static str> {
    SKILLS
        .iter()
        .find(|(name, _)| uri(name) == wanted)
        .map(|(_, text)| *text)
}

/// The frontmatter of a `SKILL.md` as an object: the lines between the first two `---`, each
/// `key: value` with the value as written (the skills here keep to plain one-line strings).
fn frontmatter(text: &str) -> Value {
    let mut fields = serde_json::Map::new();
    let mut lines = text.lines();
    if lines.next() == Some("---") {
        for line in lines.take_while(|line| *line != "---") {
            if let Some((key, value)) = line.split_once(": ") {
                fields.insert(key.to_owned(), Value::String(value.trim().to_owned()));
            }
        }
    }
    Value::Object(fields)
}

/// One entry of `skills/list`: the files are the `SKILL.md` alone, with the digest and the
/// size of the bytes `resources/read` gives.
fn entry(name: &str, text: &str) -> Value {
    let digest: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    json!({
        "uri": uri(name),
        "frontmatter": frontmatter(text),
        "resources": [{
            "uri": uri(name),
            "digest": format!("sha256:{digest}"),
            "size": text.len(),
        }],
    })
}

/// `skills/list`: all of them in one page.
pub fn list() -> Value {
    let skills: Vec<Value> = SKILLS
        .iter()
        .map(|(name, text)| entry(name, text))
        .collect();
    json!({"resultType": "complete", "skills": skills})
}

/// `skills/get`: the entry of the skill whose `SKILL.md` is `params.uri`.
pub fn get(params: &Value) -> Result<Value, String> {
    let wanted = params["uri"].as_str().unwrap_or_default();
    SKILLS
        .iter()
        .find(|(name, _)| uri(name) == wanted)
        .map(|(name, text)| json!({"resultType": "complete", "skill": entry(name, text)}))
        .ok_or_else(|| unknown(wanted))
}

/// `resources/list`: the skills are this server's only resources.
pub fn resources() -> Value {
    let resources: Vec<Value> = SKILLS
        .iter()
        .map(|(name, text)| {
            json!({
                "uri": uri(name),
                "name": name,
                "description": frontmatter(text)["description"],
                "mimeType": "text/markdown",
                "size": text.len(),
            })
        })
        .collect();
    json!({"resources": resources})
}

/// `resources/read` of `params.uri`.
pub fn read(params: &Value) -> Result<Value, String> {
    let wanted = params["uri"].as_str().unwrap_or_default();
    let text = text(wanted).ok_or_else(|| unknown(wanted))?;
    Ok(json!({"contents": [{"uri": wanted, "mimeType": "text/markdown", "text": text}]}))
}

fn unknown(wanted: &str) -> String {
    let known: Vec<String> = SKILLS.iter().map(|(name, _)| uri(name)).collect();
    format!(
        "no such resource: {wanted:?} (this server has {})",
        known.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_skill_is_listed_under_its_name_with_the_digest_of_what_is_read() {
        let listed = list();
        let skills = listed["skills"].as_array().unwrap();
        assert_eq!(skills.len(), SKILLS.len());
        for skill in skills {
            let uri = skill["uri"].as_str().unwrap();
            let name = skill["frontmatter"]["name"].as_str().unwrap();
            assert_eq!(uri, format!("skill://{name}/SKILL.md"));
            // The naming rules of Agent Skills: lowercase letters, digits and single hyphens,
            // at most 64 characters; a description of at most 1,024.
            assert!(name.len() <= 64 && !name.starts_with('-') && !name.ends_with('-'));
            assert!(!name.contains("--"));
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            );
            let description = skill["frontmatter"]["description"].as_str().unwrap();
            assert!(!description.is_empty() && description.len() <= 1024);
            assert_eq!(skill["frontmatter"].as_object().unwrap().len(), 2);
            // The values stay plain YAML scalars, so that a client that parses the frontmatter
            // as YAML reads what `skills/list` says: no ": " or " #" inside, and no indicator
            // first (MCPJam Inspector 2026-12-16: three descriptions with ": " did not parse,
            // `frontmatter_drift`).
            for value in [name, description] {
                assert!(
                    !value.contains(": ") && !value.contains(" #") && !value.ends_with(':'),
                    "{name}: {value}"
                );
                assert!(
                    !value.starts_with(|c: char| "-?:,[]{}#&*!|>'\"%@`".contains(c)),
                    "{name}: {value}"
                );
            }

            let read = read(&json!({"uri": uri})).unwrap();
            let text = read["contents"][0]["text"].as_str().unwrap();
            let files = skill["resources"].as_array().unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(files[0]["uri"], uri);
            assert_eq!(files[0]["size"], text.len());
            let digest: String = Sha256::digest(text.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(files[0]["digest"], format!("sha256:{digest}"));
            assert_eq!(get(&json!({"uri": uri})).unwrap()["skill"], *skill);
            // The frontmatter is every line of the file's own, and the body follows it.
            let head: Vec<&str> = text.lines().skip(1).take_while(|l| *l != "---").collect();
            assert_eq!(
                head,
                [
                    format!("name: {name}"),
                    format!("description: {description}")
                ]
            );
        }
        // The skill `instructions` points at is one of them.
        let first = "skill://qql-start/SKILL.md";
        assert!(text(first).is_some() && crate::mcp::INSTRUCTIONS.contains(first));
    }

    #[test]
    fn a_uri_this_server_does_not_have_is_refused() {
        for uri in [
            "skill://qql-start",
            "skill://nothing/SKILL.md",
            "file:///etc/passwd",
            "",
        ] {
            assert!(read(&json!({"uri": uri})).is_err());
            assert!(get(&json!({"uri": uri})).is_err());
        }
        assert!(read(&Value::Null).is_err());
    }

    #[test]
    fn the_tools_a_skill_names_are_tools_of_this_server() {
        let tools = crate::mcp::tool_names();
        for (name, text) in SKILLS {
            let named = text
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .filter(|word| {
                    ["qql_", "strategy_", "feature_"]
                        .iter()
                        .any(|prefix| word.starts_with(prefix))
                });
            for word in named {
                assert!(tools.iter().any(|tool| tool == word), "{name}: {word}");
            }
        }
    }

    /// The DigScript a skill shows is a script that passes the check: each fenced
    /// `digscript` block is compiled as the script of an FX trial (no Service, no data).
    #[test]
    fn the_scripts_a_skill_shows_pass_the_check() {
        let mut seen = 0;
        for (name, text) in SKILLS {
            for block in text.split("```digscript\n").skip(1) {
                let script = block.split("```").next().unwrap();
                let query = json!({
                    "kind": "fx_trial",
                    "asset": "gmo.fx.usdjpy.m1",
                    "strategy": {"definition": {"script": script}},
                    "from": "2026-06-01",
                    "to": "2026-06-30",
                    "slippage_bps": 0.3,
                });
                crate::qql::fx_trial_query(std::path::Path::new("."), &query)
                    .unwrap_or_else(|e| panic!("{name}: {} {}", e.code, e.message));
                seen += 1;
            }
        }
        assert!(seen >= 1);
    }

    #[test]
    fn the_files_provider_build_names_are_in_the_kit() {
        let kit = include_str!("../../../scripts/provider-kit.mjs");
        let skill = named("provider-build").unwrap();
        let paths: Vec<&str> = skill
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|word| word.starts_with("docs/") || word.starts_with("examples/"))
            .collect();
        assert!(paths.len() >= 5, "{paths:?}");
        for path in paths {
            let file = path.trim_end_matches('/');
            assert!(
                kit.contains(&format!("\"{file}")),
                "provider-build names {path}, which the kit does not carry"
            );
        }
    }
}
