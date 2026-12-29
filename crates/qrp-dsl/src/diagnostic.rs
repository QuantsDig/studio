//! Source-located diagnostics. Codes are fixed strings listed in docs/spec/dsl.md; messages
//! are Japanese for the editor.

use std::fmt;

/// A half-open range of character (Unicode scalar value) offsets into the whole source.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Span {
        Span { start, end }
    }

    pub fn to(self, other: Span) -> Span {
        Span::new(self.start, other.end)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Diagnostic {
        Diagnostic {
            code,
            message: message.into(),
            span,
        }
    }
}

/// How an unknown-field message begins the list of the fields the alias has. The list is
/// the message's tail, so every reader of the message (a QQL error is its text alone) gets
/// it; a reader with fields of its own takes it off with [`Diagnostic::known_fields`].
pub(crate) const KNOWN_FIELDS: &str = "（使えるfield: ";

/// A message for a reader that has the text alone (a QQL error): when the message names
/// near fields, the list of every field is taken off (the near names are the lead; the
/// whole list is in the Strategy help). Without near names the list stays, being the only
/// lead the reader has.
pub fn brief_of_fields(message: &str) -> std::borrow::Cow<'_, str> {
    let Some((short, rest)) = message.split_once(KNOWN_FIELDS) else {
        return message.into();
    };
    match rest.split_once('）') {
        Some((_, after)) if short.contains(NEAR_NAMES) => format!("{short}{after}").into(),
        _ => message.into(),
    }
}

/// How an unknown-field message begins the names near the one written.
pub(crate) const NEAR_NAMES: &str = "。近い名前: ";

impl Diagnostic {
    /// The message without the list of the alias's fields, and that list (empty when the
    /// message has none): the editor shows the short message, and keeps the names apart.
    pub fn known_fields(&self) -> (&str, Vec<&str>) {
        match self.message.split_once(KNOWN_FIELDS) {
            Some((short, names)) => (short, names.trim_end_matches('）').split('、').collect()),
            None => (&self.message, Vec::new()),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at {}..{}: {}",
            self.code, self.span.start, self.span.end, self.message
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list of fields at a message's end comes off as names; a message without one is
    /// whole.
    #[test]
    fn the_fields_of_an_unknown_field_message_come_apart() {
        let d = Diagnostic::new(
            "DSL_UNKNOWN_ASSET_FIELD",
            format!(
                "`s` にfield `volum` はありません。近い名前: volume{KNOWN_FIELDS}open、volume）"
            ),
            Span::new(0, 1),
        );
        assert_eq!(
            d.known_fields(),
            (
                "`s` にfield `volum` はありません。近い名前: volume",
                vec!["open", "volume"]
            )
        );
        let plain = Diagnostic::new(
            "DSL_UNKNOWN_NAME",
            "`x` は宣言されていません",
            Span::new(0, 1),
        );
        assert_eq!(plain.known_fields(), ("`x` は宣言されていません", vec![]));
        // The text alone: the whole list goes only when near names lead the reader.
        assert_eq!(
            brief_of_fields(&format!("期間1: {}。", d.message)),
            "期間1: `s` にfield `volum` はありません。近い名前: volume。"
        );
        let far = format!("`s` にfield `zzz` はありません{KNOWN_FIELDS}open、volume）");
        assert_eq!(brief_of_fields(&far), far);
        assert_eq!(
            brief_of_fields("`x` は宣言されていません"),
            "`x` は宣言されていません"
        );
    }
}
