//! A JSON reader that gives every number the nearest `f64` (`str::parse::<f64>`), for the
//! answers the MCP tools hand on.
//!
//! `serde_json::from_str` reads a decimal of 16–17 digits to within 1 ulp unless its
//! `float_roundtrip` feature is on, so a number the Service wrote (shortest text of an `f64`)
//! could come back one bit apart (about one in ten, 旧番号 1890). That feature is global to the build
//! and also changes how every stored file is read (two tests of `qrp-qql` fail on it), so only
//! the tools' reading of the Service's answers uses this reader. The rest of what it builds is
//! what `serde_json` builds: an integer text is an `i64` or `u64` (an `f64` only past them),
//! a text with a point or an exponent is an `f64`, strings and escapes are `serde_json`'s.

use serde_json::{Map, Number, Value};

/// serde_json's own limit on how deep a document nests.
const DEPTH: usize = 128;

pub fn from_str(text: &str) -> Result<Value, String> {
    let mut reader = Reader {
        text,
        bytes: text.as_bytes(),
        at: 0,
    };
    let value = reader.value(0)?;
    reader.blanks();
    if reader.at != reader.bytes.len() {
        return Err(reader.fail("trailing characters"));
    }
    Ok(value)
}

struct Reader<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn fail(&self, what: &str) -> String {
        format!("{what} at byte {}", self.at)
    }

    fn blanks(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn word(&mut self, word: &str, value: Value) -> Result<Value, String> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.fail("expected a value"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > DEPTH {
            return Err(self.fail("recursion limit exceeded"));
        }
        self.blanks();
        match self.bytes.get(self.at) {
            None => Err(self.fail("unexpected end")),
            Some(b'n') => self.word("null", Value::Null),
            Some(b't') => self.word("true", Value::Bool(true)),
            Some(b'f') => self.word("false", Value::Bool(false)),
            Some(b'"') => self.string().map(Value::String),
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                self.blanks();
                if self.bytes.get(self.at) == Some(&b']') {
                    self.at += 1;
                    return Ok(Value::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.blanks();
                    match self.bytes.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(Value::Array(items));
                        }
                        _ => return Err(self.fail("expected `,` or `]`")),
                    }
                }
            }
            Some(b'{') => {
                self.at += 1;
                let mut members = Map::new();
                self.blanks();
                if self.bytes.get(self.at) == Some(&b'}') {
                    self.at += 1;
                    return Ok(Value::Object(members));
                }
                loop {
                    self.blanks();
                    if self.bytes.get(self.at) != Some(&b'"') {
                        return Err(self.fail("expected a key"));
                    }
                    let key = self.string()?;
                    self.blanks();
                    if self.bytes.get(self.at) != Some(&b':') {
                        return Err(self.fail("expected `:`"));
                    }
                    self.at += 1;
                    members.insert(key, self.value(depth + 1)?);
                    self.blanks();
                    match self.bytes.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            return Ok(Value::Object(members));
                        }
                        _ => return Err(self.fail("expected `,` or `}`")),
                    }
                }
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.fail("expected a value")),
        }
    }

    /// The string at `at` (its quotes included), read by serde_json.
    fn string(&mut self) -> Result<String, String> {
        let start = self.at;
        self.at += 1;
        loop {
            match self.bytes.get(self.at) {
                None => return Err(self.fail("unterminated string")),
                Some(b'\\') => self.at += 2,
                Some(b'"') => {
                    self.at += 1;
                    break;
                }
                Some(_) => self.at += 1,
            }
        }
        serde_json::from_str(&self.text[start..self.at.min(self.text.len())])
            .map_err(|e| format!("{e} (string at byte {start})"))
    }

    fn number(&mut self) -> Result<Value, String> {
        let start = self.at;
        while matches!(
            self.bytes.get(self.at),
            Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        ) {
            self.at += 1;
        }
        let token = &self.text[start..self.at];
        // JSON's grammar: no leading `+`, no leading zero before a digit, a digit around `.`.
        let digits = token.strip_prefix('-').unwrap_or(token);
        let bad = digits.is_empty()
            || digits.starts_with(['+', '.', 'e', 'E'])
            || (digits.len() > 1
                && digits.starts_with('0')
                && digits.as_bytes()[1].is_ascii_digit())
            || token.contains("+-")
            || token.contains(".e")
            || token.contains(".E")
            || token.ends_with(['.', 'e', 'E', '+', '-'])
            || token.matches('.').count() > 1;
        if bad {
            return Err(format!("invalid number `{token}` at byte {start}"));
        }
        let integer = !token.contains(['.', 'e', 'E']);
        if integer && token != "-0" {
            if let Ok(n) = token.parse::<i64>() {
                return Ok(Value::from(n));
            }
            if let Ok(n) = token.parse::<u64>() {
                return Ok(Value::from(n));
            }
        }
        let f = token
            .parse::<f64>()
            .map_err(|_| format!("invalid number `{token}` at byte {start}"))?;
        Number::from_f64(f)
            .map(Value::Number)
            .ok_or_else(|| format!("number `{token}` out of range at byte {start}"))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    /// What serde_json builds for a document with no number it rounds differently is what this
    /// reader builds, down to which numbers are integers.
    #[test]
    fn it_builds_what_serde_json_builds() {
        for text in [
            r#"{"a":[1,-2,3.5,1e3,-0,0,0.0,1E-2,18446744073709551615,-9223372036854775808],"b":{"c":null,"d":true,"e":false},"s":"x\"y\u00e9\ud83d\ude00\n","empty":[],"o":{}}"#,
            " [ 1 , 2 ] ",
            "9223372036854775808",
            "18446744073709551616",
            "-9223372036854775809",
            "123456789012345678901234567890",
            r#""plain""#,
            "0.5",
            "-0.0",
        ] {
            let ours = super::from_str(text).unwrap();
            let theirs: Value = serde_json::from_str(text).unwrap();
            // Compare as texts too: `1` and `1.0` are equal as `f64` but not as JSON.
            assert_eq!(ours, theirs, "{text}");
            assert_eq!(ours.to_string(), theirs.to_string(), "{text}");
        }
    }

    #[test]
    fn it_refuses_what_serde_json_refuses() {
        for text in [
            "",
            " ",
            "[",
            "[1,]",
            "{\"a\":}",
            "{\"a\" 1}",
            "{1:2}",
            "01",
            "+1",
            "1.",
            ".5",
            "1e",
            "--1",
            "1 2",
            "nul",
            "tru",
            "\"abc",
            "\"\\x\"",
            "[1 2]",
            "{\"a\":1,}",
            "-",
            "1.2.3",
            "1e+",
        ] {
            assert!(
                serde_json::from_str::<Value>(text).is_err(),
                "{text:?} is invalid"
            );
            assert!(super::from_str(text).is_err(), "{text:?}");
        }
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert!(super::from_str(&deep).is_err());
        let near = format!("{}{}", "[".repeat(100), "]".repeat(100));
        assert!(super::from_str(&near).is_ok());
    }

    /// The point of the reader: every number is the nearest `f64`, and a whole number that an
    /// `f64` cannot hold (an id, a count, a time) stays whole.
    #[test]
    fn a_number_is_the_nearest_f64_and_a_whole_number_keeps_its_digits() {
        let mut state = 88172645463325252u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..50_000 {
            let f = (next() >> 11) as f64 / (1u64 << 53) as f64 * 1000.0 - 300.0;
            let text = json!(f * 1.0000000137).to_string();
            let read = super::from_str(&text).unwrap();
            assert_eq!(
                read.as_f64().unwrap().to_bits(),
                text.parse::<f64>().unwrap().to_bits(),
                "{text}"
            );
        }
        let big = super::from_str(r#"{"id":9007199254740993,"time":1766750000123456789,"n":-9007199254740993,"top":18446744073709551615}"#).unwrap();
        assert_eq!(big["id"].as_u64(), Some(9_007_199_254_740_993));
        assert_eq!(big["time"].as_i64(), Some(1_766_750_000_123_456_789));
        assert_eq!(big["n"].as_i64(), Some(-9_007_199_254_740_993));
        assert_eq!(big["top"].as_u64(), Some(u64::MAX));
        assert_eq!(
            big.to_string(),
            r#"{"id":9007199254740993,"n":-9007199254740993,"time":1766750000123456789,"top":18446744073709551615}"#
        );
    }
}
