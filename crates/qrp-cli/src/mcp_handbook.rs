//! The handbook (docs/handbook) as texts a client's AI looks up (runtime.md §1.3,
//! `handbook_search` and `handbook_read` of explore.rs): what a person would open the Help
//! for, the AI answers from the same chapters.
//!
//! The chapters are kept in the binary, so the texts are those of this very version and need
//! no running Service and no network. They are the Markdown the handbook is built from, with
//! what only the built pages hold taken out: a picture is left out, a label of the screen
//! (`{{ui:…}}`) is the label, and a table made from the code (`{{gen:…}}`) names the tool
//! that returns it.

use serde_json::{Value, json};

/// Where the built handbook is read (frontend/src/handbookWeb.ts): one fixed address.
const DOCS: &str = "https://quantsdig.com/docs/";

/// Every chapter: its page's name and its Markdown.
const CHAPTERS: [(&str, &str); 17] = [
    (
        "00-intro",
        include_str!("../../../docs/handbook/00-intro.md"),
    ),
    (
        "01-install",
        include_str!("../../../docs/handbook/01-install.md"),
    ),
    ("02-data", include_str!("../../../docs/handbook/02-data.md")),
    (
        "03-strategy",
        include_str!("../../../docs/handbook/03-strategy.md"),
    ),
    ("04-dsl", include_str!("../../../docs/handbook/04-dsl.md")),
    (
        "05-instrument",
        include_str!("../../../docs/handbook/05-instrument.md"),
    ),
    (
        "06-backtest",
        include_str!("../../../docs/handbook/06-backtest.md"),
    ),
    (
        "07-operations",
        include_str!("../../../docs/handbook/07-operations.md"),
    ),
    ("08-qql", include_str!("../../../docs/handbook/08-qql.md")),
    (
        "09-chart",
        include_str!("../../../docs/handbook/09-chart.md"),
    ),
    (
        "10-feature",
        include_str!("../../../docs/handbook/10-feature.md"),
    ),
    (
        "11-rules",
        include_str!("../../../docs/handbook/11-rules.md"),
    ),
    (
        "12-glossary",
        include_str!("../../../docs/handbook/12-glossary.md"),
    ),
    (
        "13-trouble",
        include_str!("../../../docs/handbook/13-trouble.md"),
    ),
    (
        "14-dsl-reference",
        include_str!("../../../docs/handbook/14-dsl-reference.md"),
    ),
    (
        "15-basics",
        include_str!("../../../docs/handbook/15-basics.md"),
    ),
    ("16-ai", include_str!("../../../docs/handbook/16-ai.md")),
];

/// The most characters of text one `handbook_read` returns: a longer chapter is read a
/// section at a time.
const MAX_READ_CHARS: usize = 16_000;

/// The names of the chapters, in order.
pub fn chapter_names() -> Vec<&'static str> {
    CHAPTERS.iter().map(|(name, _)| *name).collect()
}

/// A part of a chapter under one `##` heading (the first: what comes before any).
struct Section {
    chapter: &'static str,
    /// The chapter's title (its `#` line).
    title: String,
    /// The `##` heading; the chapter's title for the part before the first.
    heading: String,
    /// The heading's place in the built page (none for the part before the first).
    anchor: Option<String>,
    text: String,
}

impl Section {
    fn page(&self) -> String {
        match &self.anchor {
            Some(anchor) => format!("{DOCS}{}.html#{anchor}", self.chapter),
            None => format!("{DOCS}{}.html", self.chapter),
        }
    }
}

/// What a `{{gen:NAME}}` of a chapter says here: the tool that returns the table.
fn generated(name: &str) -> &'static str {
    match name {
        "qql-examples" => "（QQL の例は道具 qql_examples が返します）",
        _ => "（この表は道具 strategy_check の `help: true` が返します）",
    }
}

/// A line of a chapter as the AI reads it; `None`: left out.
fn line_read(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.starts_with("<!--") || trimmed.starts_with("![") {
        return None;
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find("{{") {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find("}}") else {
            break;
        };
        let inner = &rest[at + 2..at + end];
        match inner.split_once(':') {
            Some(("ui", label)) => {
                out.push('「');
                out.push_str(label);
                out.push('」');
            }
            Some(("gen", name)) => out.push_str(generated(name)),
            _ => out.push_str(&rest[at..at + end + 2]),
        }
        rest = &rest[at + end + 2..];
    }
    out.push_str(rest);
    Some(unlinked(&out))
}

/// `line` with each link `[words](address)` as its words: the pages' addresses are of the
/// built handbook, and a chapter is read here by its name.
fn unlinked(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(middle) = rest.find("](") {
        let (Some(open), Some(close)) = (rest[..middle].rfind('['), rest[middle..].find(')'))
        else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..middle]);
        rest = &rest[middle + close + 1..];
    }
    out.push_str(rest);
    out
}

/// A heading's id in the built page (`slug` of scripts/build-handbook.mjs).
fn slug(heading: &str) -> String {
    heading
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .replace(['<', '>', '"', '\'', '`'], "")
}

/// The names of the features that are shut in this version (`docs/release/shut.json`).
fn shut_features() -> Vec<String> {
    let list: Value = serde_json::from_str(include_str!("../../../docs/release/shut.json"))
        .unwrap_or(Value::Null);
    list["shut"]
        .as_array()
        .map(|shut| {
            shut.iter()
                .filter_map(|one| one["feature"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn sections() -> Vec<Section> {
    let mut out = Vec::new();
    for (chapter, markdown) in CHAPTERS {
        let mut title = String::new();
        let mut current: Option<Section> = None;
        let mut fenced = false;
        // A passage between a line `{{only:NAME}}` and a line `{{/only}}` belongs to one feature: of a shut feature
        // (docs/release/shut.json) it is left out, as in the built handbook; otherwise only the two lines go.
        let mut left_out = false;
        for line in markdown.lines() {
            if let Some(feature) = line
                .trim_end()
                .strip_prefix("{{only:")
                .and_then(|rest| rest.strip_suffix("}}"))
            {
                left_out = shut_features().iter().any(|name| name == feature);
                continue;
            }
            if line.trim_end() == "{{/only}}" {
                left_out = false;
                continue;
            }
            if left_out {
                continue;
            }
            fenced ^= line.trim_start().starts_with("```");
            if !fenced && title.is_empty() && line.starts_with("# ") {
                title = line[2..].trim().to_owned();
                current = Some(Section {
                    chapter,
                    title: title.clone(),
                    heading: title.clone(),
                    anchor: None,
                    text: String::new(),
                });
                continue;
            }
            if !fenced && line.starts_with("## ") {
                out.extend(current.take());
                let heading = line[3..].trim().to_owned();
                current = Some(Section {
                    chapter,
                    title: title.clone(),
                    anchor: Some(slug(&heading)),
                    heading,
                    text: String::new(),
                });
                continue;
            }
            if let (Some(section), Some(line)) = (&mut current, line_read(line)) {
                // Blank lines are kept one at a time.
                if !(line.trim().is_empty() && section.text.ends_with("\n\n")) {
                    section.text.push_str(&line);
                    section.text.push('\n');
                }
            }
        }
        out.extend(current);
    }
    for section in &mut out {
        section.text = section.text.trim().to_owned();
    }
    out
}

/// The text around the first place `term` is in `text`, about `around` characters each way.
fn excerpt(text: &str, term: &str, around: usize) -> String {
    let lower = text.to_lowercase();
    let at = lower.find(term).unwrap_or(0);
    // Character boundaries of the original near the place found in the lowered text.
    let at = (0..=at.min(text.len()))
        .rev()
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(0);
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(around)
        .map_or(0, |(i, _)| i);
    let end = text[at..]
        .char_indices()
        .nth(around * 2)
        .map_or(text.len(), |(i, _)| at + i);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(&text[start..end].replace('\n', " "));
    if end < text.len() {
        out.push('…');
    }
    out
}

/// `handbook_search`: the sections that hold the words of `query` (separated by spaces), the
/// ones that hold every word first, then by how often; at most `limit`.
pub fn search(query: &str, limit: usize) -> Value {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found: Vec<(usize, usize, Value)> = Vec::new();
    for section in sections() {
        let heading = format!("{} {}", section.title, section.heading).to_lowercase();
        let text = section.text.to_lowercase();
        let mut held = 0;
        let mut weight = 0;
        let mut first = None;
        for term in &terms {
            let in_heading = heading.matches(term.as_str()).count();
            let in_text = text.matches(term.as_str()).count();
            if in_heading + in_text > 0 {
                held += 1;
                weight += in_heading * 20 + in_text;
                if first.is_none() && in_text > 0 {
                    first = Some(term.as_str());
                }
            }
        }
        if held == 0 {
            continue;
        }
        let said = json!({
            "chapter": section.chapter,
            "chapter_title": section.title,
            "section": section.heading,
            "page": section.page(),
            "chars": section.text.chars().count(),
            "excerpt": excerpt(&section.text, first.unwrap_or(""), 80),
        });
        found.push((held, weight, said));
    }
    found.sort_by_key(|a| std::cmp::Reverse((a.0, a.1)));
    let total = found.len();
    json!({
        "query": query,
        "found": total,
        "sections": found.into_iter().take(limit).map(|(_, _, said)| said).collect::<Vec<_>>(),
    })
}

/// `handbook_read`: a chapter's sections (their headings and lengths), and the text of one
/// section, or of the whole chapter when it is short enough. Without a chapter: the chapters.
pub fn read(chapter: Option<&str>, section: Option<&str>) -> Result<Value, String> {
    let all = sections();
    let Some(chapter) = chapter else {
        let mut chapters: Vec<Value> = Vec::new();
        for (name, _) in CHAPTERS {
            let of: Vec<&Section> = all.iter().filter(|s| s.chapter == name).collect();
            chapters.push(json!({
                "chapter": name,
                "title": of.first().map(|s| s.title.as_str()),
                "page": format!("{DOCS}{name}.html"),
                "chars": of.iter().map(|s| s.text.chars().count()).sum::<usize>(),
                "sections": of.iter().filter(|s| s.anchor.is_some()).map(|s| s.heading.as_str()).collect::<Vec<_>>(),
            }));
        }
        return Ok(json!({ "chapters": chapters }));
    };
    let of: Vec<&Section> = all.iter().filter(|s| s.chapter == chapter).collect();
    if of.is_empty() {
        return Err(format!(
            "`chapter` must be one of {}",
            chapter_names().join(", ")
        ));
    }
    let outline: Vec<Value> = of
        .iter()
        .map(|s| json!({"section": s.heading, "chars": s.text.chars().count(), "page": s.page()}))
        .collect();
    let title = of[0].title.clone();
    if let Some(wanted) = section {
        let Some(found) = of
            .iter()
            .find(|s| s.heading == wanted || s.anchor.as_deref() == Some(wanted))
        else {
            return Err(format!(
                "`section` must be one of the chapter's sections: {}",
                of.iter()
                    .map(|s| s.heading.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            ));
        };
        return Ok(json!({
            "chapter": chapter,
            "chapter_title": title,
            "section": found.heading,
            "page": found.page(),
            "text": found.text,
        }));
    }
    let chars: usize = of.iter().map(|s| s.text.chars().count()).sum();
    let mut said = json!({
        "chapter": chapter,
        "chapter_title": title,
        "page": format!("{DOCS}{chapter}.html"),
        "chars": chars,
        "sections": outline,
    });
    if chars <= MAX_READ_CHARS {
        let text: Vec<String> = of
            .iter()
            .map(|s| match s.anchor {
                Some(_) => format!("## {}\n\n{}", s.heading, s.text),
                None => s.text.clone(),
            })
            .collect();
        said["text"] = json!(text.join("\n\n"));
    } else {
        said["note"] = json!(format!(
            "The chapter is {chars} characters: read it a section at a time (give `section`)."
        ));
    }
    Ok(said)
}

/// `GET /api/handbook?chapter=&section=` (`search` false) and `GET /api/handbook/search?q=&limit=` (`search` true):
/// the answers of the tools `handbook_read` and `handbook_search`, for the screen.
pub fn respond(search_for: bool, query: &str) -> crate::http::Response {
    use crate::http::Response;
    let value = |key: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| crate::fx_view::unescaped(&value.replace('+', " ")))
            .filter(|value| !value.trim().is_empty())
    };
    let refused = |message: &str| Response::error(400, "INVALID_HANDBOOK_QUERY", message);
    if search_for {
        let Some(words) = value("q") else {
            return refused("`q` is needed: a few words to look for");
        };
        let limit = match value("limit").map(|limit| limit.parse::<usize>()) {
            None => 8,
            Some(Ok(limit)) if (1..=20).contains(&limit) => limit,
            Some(_) => return refused("`limit` must be a whole number from 1 to 20"),
        };
        return Response::json(200, &search(words.trim(), limit));
    }
    let (chapter, section) = (value("chapter"), value("section"));
    if chapter.is_none() && section.is_some() {
        return refused("`section` is given with `chapter`");
    }
    match read(chapter.as_deref(), section.as_deref()) {
        Ok(found) => Response::json(200, &found),
        Err(why) => refused(&why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every chapter of docs/handbook is here, with a title and text, and nothing that only
    /// the built pages hold is left in the text.
    #[test]
    fn every_chapter_is_read_as_text() {
        let on_disk =
            std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/handbook"))
                .unwrap()
                .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
                .filter(|name| name.ends_with(".md") && name != "README.md")
                .count();
        assert_eq!(on_disk, CHAPTERS.len());
        let all = sections();
        // A word of a shut feature is in no text (the build of the handbook holds the same line).
        let shut: Value =
            serde_json::from_str(include_str!("../../../docs/release/shut.json")).unwrap();
        for one in shut["shut"].as_array().unwrap() {
            for word in one["words"].as_array().unwrap() {
                let word = word.as_str().unwrap();
                assert!(
                    all.iter()
                        .all(|s| !s.text.contains(word) && !s.heading.contains(word)),
                    "{word}"
                );
            }
        }
        for name in chapter_names() {
            let of: Vec<&Section> = all.iter().filter(|s| s.chapter == name).collect();
            assert!(!of.is_empty() && !of[0].title.is_empty(), "{name}");
            for section in of {
                assert!(!section.text.contains("{{"), "{name} {}", section.heading);
                assert!(!section.text.contains("<!--"), "{name} {}", section.heading);
                assert!(
                    !section.text.contains("]("),
                    "{name} {}: a picture or a link",
                    section.heading
                );
            }
        }
    }

    #[test]
    fn a_search_gives_the_sections_that_hold_every_word_first() {
        let found = search("Strategy 保存", 5);
        let sections = found["sections"].as_array().unwrap();
        assert!(!sections.is_empty() && sections.len() <= 5);
        let first = &sections[0];
        assert!(first["page"].as_str().unwrap().starts_with(DOCS));
        let read = read(first["chapter"].as_str(), first["section"].as_str()).unwrap();
        let text = read["text"].as_str().unwrap().to_lowercase();
        assert!(
            text.contains("strategy") || read["section"].as_str().unwrap().contains("Strategy")
        );
        assert_eq!(search("どこにも無い語xyzzy", 5)["found"], 0);
    }

    #[test]
    fn a_read_gives_the_chapters_a_chapter_or_a_section() {
        let chapters = read(None, None).unwrap();
        assert_eq!(
            chapters["chapters"].as_array().unwrap().len(),
            CHAPTERS.len()
        );
        // A long chapter gives its sections, and a section its text.
        let long = read(Some("08-qql"), None).unwrap();
        assert!(long.get("text").is_none() && long["note"].is_string());
        let section = long["sections"][1]["section"].as_str().unwrap().to_owned();
        let one = read(Some("08-qql"), Some(&section)).unwrap();
        assert!(!one["text"].as_str().unwrap().is_empty());
        // A short one comes whole.
        let short = read(Some("14-dsl-reference"), None).unwrap();
        assert!(short["text"].as_str().unwrap().contains("strategy_check"));
        assert!(read(Some("nothing"), None).is_err());
        // The screen's door gives the same answers.
        let body = |search_for: bool, query: &str| {
            let response = respond(search_for, query);
            (
                response.status,
                serde_json::from_slice::<Value>(&response.body).unwrap(),
            )
        };
        assert_eq!(body(false, "chapter=14-dsl-reference"), (200, short));
        assert_eq!(body(false, ""), (200, chapters));
        assert_eq!(
            body(true, "q=Strategy+%E4%BF%9D%E5%AD%98&limit=5"),
            (200, search("Strategy 保存", 5))
        );
        for (search_for, query) in [
            (true, ""),
            (true, "q=a&limit=0"),
            (false, "section=x"),
            (false, "chapter=nothing"),
        ] {
            let (status, answer) = body(search_for, query);
            assert_eq!(
                (status, &answer["error"]["code"]),
                (400, &json!("INVALID_HANDBOOK_QUERY")),
                "{query}"
            );
        }
        assert!(read(Some("08-qql"), Some("無い節")).is_err());
    }
}
