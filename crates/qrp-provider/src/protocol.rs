//! メッセージの形(provider.md §2.2)と版(§0)。

use std::fmt;
use std::io::{self, BufRead};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 1行の上限(§2.1)。
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// `MAJOR.MINOR`。PATCH は持たない(§0)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
}

impl Version {
    pub const fn new(major: u32, minor: u32) -> Self {
        Self { major, minor }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (major, minor) = text.split_once('.')?;
        let digits =
            |s: &str| !s.is_empty() && s.len() <= 6 && s.bytes().all(|c| c.is_ascii_digit());
        if !digits(major) || !digits(minor) {
            return None;
        }
        Some(Self {
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

impl Serialize for Version {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Version::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("not a MAJOR.MINOR version: {text:?}")))
    }
}

/// 話せる版の範囲(両端を含む)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub min: Version,
    pub max: Version,
}

impl Range {
    /// 共通する最大の版(§0)。範囲は1つの MAJOR の中(`is_single_major`)なので、重なりの上端がそれになる。
    /// 重なりがなければ `None`(MAJOR が違えば重ならない)。
    pub fn common_max(&self, other: &Range) -> Option<Version> {
        let lo = self.min.max(other.min);
        let hi = self.max.min(other.max);
        (lo <= hi).then_some(hi)
    }

    /// 両端が同じ MAJOR で、min <= max。
    pub fn is_single_major(&self) -> bool {
        self.min.major == self.max.major && self.min <= self.max
    }

    pub fn contains(&self, v: Version) -> bool {
        self.min <= v && v <= self.max
    }
}

/// プロバイダの失敗(§5.1)。`retryable` と `needs_human` はプロバイダが必ず書く。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderError {
    pub code: String,
    #[serde(default)]
    pub message: String,
    pub retryable: bool,
    pub needs_human: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// 通知(§2.2・§7)。
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Event {
    pub event: String,
    pub epoch: String,
    pub seq: u64,
    pub at: String,
    #[serde(default)]
    pub data: Value,
}

/// プロバイダ→QRP の1行。
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Response {
        id: u64,
        result: Result<Value, ProviderError>,
    },
    Event(Event),
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

/// 要求の1行(改行なし)。
pub fn encode_request(id: u64, method: &str, params: &Value) -> String {
    serde_json::json!({"id": id, "method": method, "params": params}).to_string()
}

pub fn parse_line(line: &str) -> Result<Incoming, ParseError> {
    let value: Value =
        serde_json::from_str(line).map_err(|e| ParseError(format!("not JSON: {e}")))?;
    let Value::Object(map) = &value else {
        return Err(ParseError("a message is not a JSON object".into()));
    };
    if map.contains_key("event") {
        let event: Event =
            serde_json::from_value(value).map_err(|e| ParseError(format!("bad event: {e}")))?;
        return Ok(Incoming::Event(event));
    }
    let id = map
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| ParseError("a response has no integer id".into()))?;
    match (map.get("result"), map.get("error")) {
        (Some(result), None) => Ok(Incoming::Response {
            id,
            result: Ok(result.clone()),
        }),
        (None, Some(error)) => {
            let error: ProviderError = serde_json::from_value(error.clone()).map_err(|e| {
                ParseError(format!(
                    "bad error (retryable and needs_human are required): {e}"
                ))
            })?;
            Ok(Incoming::Response {
                id,
                result: Err(error),
            })
        }
        _ => Err(ParseError(
            "a response has exactly one of result and error".into(),
        )),
    }
}

/// 1行を `limit` バイトまで読む。読み終えたら `Some(line)`(改行は除く)、EOF なら `None`、
/// 上限を超えたら `InvalidData`。上限を超える行を丸ごとメモリに取らない。
pub fn read_line_limited<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<Option<String>> {
    let mut line: Vec<u8> = Vec::new();
    loop {
        let (consumed, done) = {
            let chunk = reader.fill_buf()?;
            if chunk.is_empty() {
                // EOF。改行のない残りは捨てる(途中で切れた行は信用しない)。
                return Ok(None);
            }
            match chunk.iter().position(|&b| b == b'\n') {
                Some(at) => {
                    if line.len() + at > limit {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "a line is over the limit",
                        ));
                    }
                    line.extend_from_slice(&chunk[..at]);
                    (at + 1, true)
                }
                None => {
                    if line.len() + chunk.len() > limit {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "a line is over the limit",
                        ));
                    }
                    line.extend_from_slice(chunk);
                    (chunk.len(), false)
                }
            }
        };
        reader.consume(consumed);
        if done {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return String::from_utf8(line)
                .map(Some)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a line is not UTF-8"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_parse_and_compare() {
        assert_eq!(Version::parse("0.1"), Some(Version::new(0, 1)));
        assert!(Version::parse("0.10").unwrap() > Version::parse("0.9").unwrap());
        for bad in ["", "1", "1.", ".1", "1.2.3", "a.b", "-1.0"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    fn range(a: &str, b: &str) -> Range {
        Range {
            min: Version::parse(a).unwrap(),
            max: Version::parse(b).unwrap(),
        }
    }

    #[test]
    fn the_common_max_stays_within_one_major() {
        assert_eq!(
            range("0.1", "0.3").common_max(&range("0.2", "0.5")),
            Some(Version::new(0, 3))
        );
        assert_eq!(
            range("0.1", "0.1").common_max(&range("0.1", "0.1")),
            Some(Version::new(0, 1))
        );
        assert_eq!(range("0.1", "0.2").common_max(&range("0.3", "0.4")), None);
        // MAJORが違えば共通はない。
        assert_eq!(range("0.1", "0.4").common_max(&range("1.0", "1.2")), None);
        assert!(range("0.1", "0.4").is_single_major());
        assert!(!range("0.1", "1.0").is_single_major() && !range("0.4", "0.1").is_single_major());
    }

    #[test]
    fn a_response_and_an_error_and_an_event_parse() {
        assert_eq!(
            parse_line(r#"{"id": 7, "result": {"a": 1}}"#).unwrap(),
            Incoming::Response {
                id: 7,
                result: Ok(json!({"a": 1}))
            }
        );
        let failed = parse_line(r#"{"id": 8, "error": {"code": "NOT_READY", "message": "m", "retryable": true, "needs_human": false}}"#).unwrap();
        let Incoming::Response {
            id: 8,
            result: Err(error),
        } = failed
        else {
            panic!("{failed:?}")
        };
        assert!(error.retryable && !error.needs_human && error.code == "NOT_READY");
        let event = parse_line(r#"{"event": "orders", "epoch": "e1", "seq": 3, "at": "2026-11-19T01:02:03Z", "data": {"x": 1}}"#).unwrap();
        assert!(matches!(event, Incoming::Event(Event { seq: 3, .. })));
    }

    #[test]
    fn what_the_spec_requires_is_required() {
        // retryable と needs_human のないエラー、result も error もない応答、id のない応答は受け付けない。
        for bad in [
            r#"{"id": 1, "error": {"code": "X", "message": "m"}}"#,
            r#"{"id": 1}"#,
            r#"{"id": 1, "result": 1, "error": {"code": "X", "retryable": false, "needs_human": false}}"#,
            r#"{"result": 1}"#,
            r#"[1]"#,
            "not json",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_line_over_the_limit_is_refused_without_reading_it_all() {
        let mut ok = io::Cursor::new(b"abc\ndef\r\n".to_vec());
        assert_eq!(
            read_line_limited(&mut ok, 8).unwrap().as_deref(),
            Some("abc")
        );
        assert_eq!(
            read_line_limited(&mut ok, 8).unwrap().as_deref(),
            Some("def")
        );
        assert_eq!(read_line_limited(&mut ok, 8).unwrap(), None);
        let mut long = io::BufReader::with_capacity(4, io::Cursor::new(vec![b'a'; 100]));
        assert_eq!(
            read_line_limited(&mut long, 10).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        // 改行のないまま終わった残りは行として扱わない。
        let mut cut = io::Cursor::new(b"partial".to_vec());
        assert_eq!(read_line_limited(&mut cut, 100).unwrap(), None);
    }
}
