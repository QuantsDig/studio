//! Notifications of the daily report (docs/spec/trading.md §8.2): LINE (a Messaging API push)
//! and mail (SMTP over TLS).
//!
//! - `credentials/line`: `{"channel_access_token", "to"}`, private like the J-Quants key.
//! - `credentials/mail`: `{"host", "port", "username", "password", "from", "to"}`, the same.
//!
//! Neither is read back to the screen, nor written to a response or a log.

use std::path::{Path, PathBuf};
use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Address, Message, SmtpTransport, Transport};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::Error;
use crate::http::Response;
use crate::setup;

const LINE_API: &str = "https://api.line.me/";
/// The longest text of one LINE message.
const LINE_MAX_CHARS: usize = 5_000;
const LINE_CUT: &str = "\n…（長いので切りました。続きは画面で）";
const TIMEOUT: Duration = Duration::from_secs(30);
/// The longest value accepted in a credentials field.
const MAX_FIELD: usize = 1_024;

/// Test-only overrides, read by the Service at startup: LINE's base URL
/// (`http://127.0.0.1:<port>/`) and an unencrypted SMTP server (`127.0.0.1:<port>`).
pub const TEST_LINE_BASE: &str = "QRP_TEST_LINE_BASE";
pub const TEST_SMTP: &str = "QRP_TEST_SMTP";

/// Where the Service sends notifications.
pub struct Notifier {
    line_base: String,
    /// The port of the test-only unencrypted SMTP server on 127.0.0.1.
    test_smtp_port: Option<u16>,
    http: ureq::Agent,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
struct Line {
    channel_access_token: String,
    to: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
struct Mail {
    host: String,
    port: u16,
    username: String,
    password: String,
    from: String,
    to: String,
}

/// A notification channel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Channel {
    Line,
    Mail,
}

impl Channel {
    const ALL: [Channel; 2] = [Channel::Line, Channel::Mail];

    fn name(self) -> &'static str {
        match self {
            Channel::Line => "line",
            Channel::Mail => "mail",
        }
    }

    fn path(self, data_root: &Path) -> PathBuf {
        data_root.join("credentials").join(self.name())
    }
}

/// `SENT`, `NOT_CONFIGURED` or the error code of one channel's send.
pub type Outcome = String;
pub const SENT: &str = "SENT";
pub const NOT_CONFIGURED: &str = "NOT_CONFIGURED";

impl Notifier {
    /// The public LINE API and real SMTP servers, or the test-only loopback overrides.
    pub fn from_env() -> std::result::Result<Notifier, String> {
        let line_base = match std::env::var(TEST_LINE_BASE) {
            Ok(base) => {
                let loopback = base
                    .strip_prefix("http://127.0.0.1:")
                    .and_then(|rest| rest.strip_suffix('/'))
                    .is_some_and(|port| port.parse::<u16>().is_ok());
                if !loopback {
                    return Err(format!(
                        "{TEST_LINE_BASE} must be http://127.0.0.1:<port>/ (a test-only override)"
                    ));
                }
                base
            }
            Err(_) => LINE_API.to_owned(),
        };
        let test_smtp_port = match std::env::var(TEST_SMTP) {
            Ok(server) => Some(
                server
                    .strip_prefix("127.0.0.1:")
                    .and_then(|port| port.parse::<u16>().ok())
                    .ok_or_else(|| {
                        format!("{TEST_SMTP} must be 127.0.0.1:<port> (a test-only override)")
                    })?,
            ),
            Err(_) => None,
        };
        Ok(Notifier::at(&line_base, test_smtp_port))
    }

    pub(crate) fn at(line_base: &str, test_smtp_port: Option<u16>) -> Notifier {
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .build();
        Notifier {
            line_base: line_base.to_owned(),
            test_smtp_port,
            http: ureq::Agent::new_with_config(config),
        }
    }

    /// Sends `text` to every channel; the outcome of each, by name.
    pub fn send_all(&self, data_root: &Path, subject: &str, text: &str) -> Value {
        let mut sent = serde_json::Map::new();
        for channel in Channel::ALL {
            let outcome = match self.send(data_root, channel, subject, text) {
                Ok(()) => SENT.to_owned(),
                Err(code) => code,
            };
            sent.insert(channel.name().to_owned(), json!(outcome));
        }
        Value::Object(sent)
    }

    /// Sends `text` to `channel`, or the error code (`NOT_CONFIGURED` when it is not set).
    pub fn send(
        &self,
        data_root: &Path,
        channel: Channel,
        subject: &str,
        text: &str,
    ) -> std::result::Result<(), Outcome> {
        match channel {
            Channel::Line => {
                let line: Line =
                    read(&channel.path(data_root)).map_err(|_| NOT_CONFIGURED.to_owned())?;
                self.send_line(&line, text)
            }
            Channel::Mail => {
                let mail: Mail =
                    read(&channel.path(data_root)).map_err(|_| NOT_CONFIGURED.to_owned())?;
                self.send_mail(&mail, subject, text)
            }
        }
    }

    fn send_line(&self, line: &Line, text: &str) -> std::result::Result<(), Outcome> {
        let text = if text.chars().count() > LINE_MAX_CHARS {
            let keep = LINE_MAX_CHARS - LINE_CUT.chars().count();
            let mut cut: String = text.chars().take(keep).collect();
            cut.push_str(LINE_CUT);
            cut
        } else {
            text.to_owned()
        };
        let body = json!({"to": line.to, "messages": [{"type": "text", "text": text}]});
        let answer = self
            .http
            .post(format!("{}v2/bot/message/push", self.line_base))
            .header(
                "Authorization",
                &format!("Bearer {}", line.channel_access_token),
            )
            .header("Content-Type", "application/json")
            .send(body.to_string().as_bytes());
        match answer {
            Ok(response) if response.status().is_success() => Ok(()),
            Ok(response) => {
                let status = response.status().as_u16();
                eprintln!(
                    "{}",
                    json!({"event": "notify", "channel": "line", "status": status})
                );
                Err(format!("LINE_HTTP_{status}"))
            }
            Err(error) => {
                eprintln!(
                    "{}",
                    json!({"event": "notify", "channel": "line", "error": error.to_string()})
                );
                Err("LINE_UNREACHABLE".to_owned())
            }
        }
    }

    fn send_mail(
        &self,
        mail: &Mail,
        subject: &str,
        text: &str,
    ) -> std::result::Result<(), Outcome> {
        let failed = |what: &str, error: String| {
            eprintln!(
                "{}",
                json!({"event": "notify", "channel": "mail", "step": what, "error": error})
            );
            "MAIL_FAILED".to_owned()
        };
        let (from, to) = match (mail.from.parse::<Address>(), mail.to.parse::<Address>()) {
            (Ok(from), Ok(to)) => (from, to),
            _ => return Err(failed("address", "from or to is not an address".into())),
        };
        let message = Message::builder()
            .from(from.into())
            .to(to.into())
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(text.to_owned())
            .map_err(|e| failed("message", e.to_string()))?;
        let credentials = Credentials::new(mail.username.clone(), mail.password.clone());
        let transport = match self.test_smtp_port {
            Some(port) => SmtpTransport::builder_dangerous("127.0.0.1").port(port),
            // 465 is TLS from the start; any other port upgrades with STARTTLS, which is
            // required (no unencrypted fallback).
            None if mail.port == 465 => SmtpTransport::relay(&mail.host)
                .map_err(|e| failed("connect", e.to_string()))?
                .port(465),
            None => SmtpTransport::starttls_relay(&mail.host)
                .map_err(|e| failed("connect", e.to_string()))?
                .port(mail.port),
        }
        .credentials(credentials)
        .timeout(Some(TIMEOUT))
        .build();
        transport
            .send(&message)
            .map(|_| ())
            .map_err(|e| failed("send", e.to_string()))
    }
}

/// A private credentials file of `T`: `Err("MISSING")`, `Err("NOT_PRIVATE")` or the value.
fn read<T: DeserializeOwned>(path: &Path) -> std::result::Result<T, &'static str> {
    use crate::secret_file::Unreadable;
    // Credentials wrapped on another machine are to be entered again, as missing ones are.
    let text = crate::secret_file::read_text(path).map_err(|why| match why {
        Unreadable::NotPrivate => "NOT_PRIVATE",
        Unreadable::Missing | Unreadable::Locked => "MISSING",
    })?;
    serde_json::from_str(&text).map_err(|_| "MISSING")
}

fn state_of<T: DeserializeOwned>(path: &Path) -> &'static str {
    match read::<T>(path) {
        Ok(_) => "CONFIGURED",
        // Kept, and wrapped with a key this machine does not hold: to be entered again.
        Err("MISSING") if crate::secret_file::locked(path) => "LOCKED",
        Err(state) => state,
    }
}

type Answer = std::result::Result<Response, Response>;

/// `/api/notify/...` (docs/spec/trading.md §8.2).
pub fn route(
    notifier: &Notifier,
    data_root: &Path,
    method: &str,
    rest: &[&str],
    body: &Value,
) -> Option<Answer> {
    Some(match (method, rest) {
        ("GET", []) => Ok(state(data_root)),
        ("PUT", ["line"]) => save_line(data_root, body),
        ("PUT", ["mail"]) => save_mail(data_root, body),
        ("POST", ["test"]) => test(notifier, data_root, body),
        _ => return None,
    })
}

fn internal(error: Error) -> Response {
    eprintln!("qrp service: notify: {error}");
    Response::error(500, "INTERNAL", "the Service failed; see logs/service.log")
}

/// `GET /api/notify`: whether each channel is set (never its credentials).
fn state(data_root: &Path) -> Response {
    Response::json(
        200,
        &json!({
            "line": state_of::<Line>(&Channel::Line.path(data_root)),
            "mail": state_of::<Mail>(&Channel::Mail.path(data_root)),
        }),
    )
}

/// A credentials field: visible characters only (no spaces or controls), not too long.
fn field(body: &Value, name: &str) -> Option<String> {
    let value = body[name].as_str()?;
    (!value.is_empty()
        && value.len() <= MAX_FIELD
        && value.chars().all(|c| !c.is_whitespace() && !c.is_control()))
    .then(|| value.to_owned())
}

/// The SMTP password: Gmail shows an app password in groups (`abcd efgh ijkl mnop`), so its
/// spaces are dropped before it is checked as a [`field`].
fn password(body: &Value) -> Option<String> {
    let value: String = body["password"]
        .as_str()?
        .chars()
        .filter(|c| *c != ' ')
        .collect();
    field(&json!({ "password": value }), "password")
}

fn save(data_root: &Path, channel: Channel, value: &impl Serialize) -> Answer {
    let text = serde_json::to_string(value).expect("credentials serialize");
    setup::write_key(&channel.path(data_root), &text).map_err(internal)?;
    Ok(state(data_root))
}

/// `PUT /api/notify/line` `{"channel_access_token", "to"}`.
fn save_line(data_root: &Path, body: &Value) -> Answer {
    let line = match (field(body, "channel_access_token"), field(body, "to")) {
        (Some(channel_access_token), Some(to)) => Line {
            channel_access_token,
            to,
        },
        _ => {
            return Err(Response::error(
                400,
                "INVALID_NOTIFY_LINE",
                "チャネルアクセストークンと送り先のユーザーIDを、空白を含めずに入力してください",
            ));
        }
    };
    save(data_root, Channel::Line, &line)
}

/// `PUT /api/notify/mail` `{"host", "port", "username", "password", "from", "to"}`.
fn save_mail(data_root: &Path, body: &Value) -> Answer {
    let invalid = || {
        Response::error(
            400,
            "INVALID_NOTIFY_MAIL",
            "SMTPのホスト・ポート・ユーザー名・パスワードと、送信元・送り先のメールアドレスを入力してください",
        )
    };
    let port = body["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or_else(invalid)?;
    let mail = match (
        field(body, "host"),
        field(body, "username"),
        password(body),
        field(body, "from"),
        field(body, "to"),
    ) {
        (Some(host), Some(username), Some(password), Some(from), Some(to))
            if from.parse::<Address>().is_ok() && to.parse::<Address>().is_ok() =>
        {
            Mail {
                host,
                port,
                username,
                password,
                from,
                to,
            }
        }
        _ => return Err(invalid()),
    };
    save(data_root, Channel::Mail, &mail)
}

/// `POST /api/notify/test` `{"channel"}`: one test message.
fn test(notifier: &Notifier, data_root: &Path, body: &Value) -> Answer {
    let channel = match body["channel"].as_str() {
        Some("line") => Channel::Line,
        Some("mail") => Channel::Mail,
        _ => {
            return Err(Response::error(
                400,
                "INVALID_CHANNEL",
                "channel は line か mail です",
            ));
        }
    };
    match notifier.send(
        data_root,
        channel,
        &format!("{} テスト送信", crate::brand::SHORT),
        &format!(
            "{} からのテスト送信です。日次レポートはこの宛先に届きます。",
            crate::brand::NAME
        ),
    ) {
        Ok(()) => Ok(Response::json(200, &json!({"outcome": SENT}))),
        Err(code) if code == NOT_CONFIGURED => Err(Response::error(
            409,
            "NOTIFY_NOT_CONFIGURED",
            "この送り先はまだ設定されていません",
        )),
        Err(code) => Err(Response::error(502, &code, "送信できませんでした")),
    }
}

#[cfg(test)]
mod tests {
    // Used by the unix-only tests (the SMTP and LINE servers).
    #[cfg(unix)]
    use std::io::{BufRead, BufReader, Write};
    #[cfg(unix)]
    use std::net::{Ipv4Addr, TcpListener};
    #[cfg(unix)]
    use std::sync::{Arc, Mutex};
    #[cfg(unix)]
    use std::thread;

    use super::*;
    #[cfg(unix)]
    use crate::mock::Capture;

    fn answer(response: std::result::Result<Response, Response>) -> (u16, Value) {
        let response = response.unwrap_or_else(|r| r);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// A plain SMTP server on 127.0.0.1 that accepts one message and records the session.
    #[cfg(unix)]
    fn smtp() -> (u16, Arc<Mutex<String>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(String::new()));
        let kept = Arc::clone(&log);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            writer.write_all(b"220 test\r\n").unwrap();
            let mut data = false;
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                kept.lock().unwrap().push_str(&line);
                let reply: &[u8] = if data {
                    if line == ".\r\n" {
                        data = false;
                        b"250 queued\r\n"
                    } else {
                        b""
                    }
                } else if line.starts_with("EHLO") {
                    b"250-test\r\n250 AUTH PLAIN LOGIN\r\n"
                } else if line.starts_with("AUTH") {
                    b"235 ok\r\n"
                } else if line.starts_with("DATA") {
                    data = true;
                    b"354 go\r\n"
                } else if line.starts_with("QUIT") {
                    writer.write_all(b"221 bye\r\n").unwrap();
                    break;
                } else {
                    b"250 ok\r\n"
                };
                writer.write_all(reply).unwrap();
                line.clear();
            }
        });
        (port, log)
    }

    #[test]
    fn credentials_are_saved_private_and_never_answered() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let notifier = Notifier::at("http://127.0.0.1:9/", None);
        let route = |method, rest: &[&str], body: Value| {
            answer(route(&notifier, root, method, rest, &body).unwrap())
        };
        assert_eq!(
            route("GET", &[], Value::Null).1,
            json!({"line": "MISSING", "mail": "MISSING"})
        );
        let (status, body) = route(
            "PUT",
            &["line"],
            json!({"channel_access_token": "a b", "to": "U1"}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (400, Some("INVALID_NOTIFY_LINE"))
        );
        let (status, body) = route(
            "PUT",
            &["mail"],
            json!({"host": "smtp.example.com", "port": 587, "username": "u", "password": "p",
                   "from": "not an address", "to": "me@example.com"}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (400, Some("INVALID_NOTIFY_MAIL"))
        );
        let (status, body) = route("POST", &["test"], json!({"channel": "line"}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("NOTIFY_NOT_CONFIGURED"))
        );
        #[cfg(unix)]
        {
            let (status, body) = route(
                "PUT",
                &["line"],
                json!({"channel_access_token": "secret-token", "to": "U123"}),
            );
            assert_eq!(status, 200);
            assert_eq!(body, json!({"line": "CONFIGURED", "mail": "MISSING"}));
            assert!(!body.to_string().contains("secret-token"));
            assert!(crate::private::is_private(&root.join("credentials/line")).unwrap());
            // A Gmail app password as shown, in groups.
            let (status, body) = route(
                "PUT",
                &["mail"],
                json!({"host": "smtp.gmail.com", "port": 465, "username": "me@example.com",
                       "password": "abcd efgh ijkl mnop", "from": "me@example.com", "to": "me@example.com"}),
            );
            assert_eq!((status, body["mail"].as_str()), (200, Some("CONFIGURED")));
            let mail: Mail = read(&root.join("credentials/mail")).unwrap();
            assert_eq!(mail.password, "abcdefghijklmnop");
        }
    }

    #[cfg(unix)]
    #[test]
    fn line_is_a_push_with_the_token_and_mail_goes_through_smtp() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let line = Capture::start(200);
        let (port, session) = smtp();
        let notifier = Notifier::at(&line.base, Some(port));
        save(
            root,
            Channel::Line,
            &Line {
                channel_access_token: "tok".into(),
                to: "U123".into(),
            },
        )
        .ok()
        .unwrap();
        save(
            root,
            Channel::Mail,
            &Mail {
                host: "smtp.example.com".into(),
                port: 587,
                username: "user".into(),
                password: "pass".into(),
                from: "qrp@example.com".into(),
                to: "me@example.com".into(),
            },
        )
        .ok()
        .unwrap();
        let sent = notifier.send_all(root, "QuantsDig 2026-10-27 夕方のレポート", "本文です");
        assert_eq!(sent, json!({"line": "SENT", "mail": "SENT"}));
        let requests = line.requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert!(request.starts_with("POST /v2/bot/message/push "));
        assert!(request.contains("Bearer tok") || request.contains("bearer tok"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"to": "U123", "messages": [{"type": "text", "text": "本文です"}]})
        );
        let session = session.lock().unwrap().clone();
        assert!(session.contains("MAIL FROM:<qrp@example.com>"), "{session}");
        assert!(session.contains("RCPT TO:<me@example.com>"), "{session}");
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_push_is_its_status_and_a_long_text_is_cut() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let line = Capture::start(401);
        let notifier = Notifier::at(&line.base, None);
        save(
            root,
            Channel::Line,
            &Line {
                channel_access_token: "tok".into(),
                to: "U123".into(),
            },
        )
        .ok()
        .unwrap();
        let long = "あ".repeat(6_000);
        assert_eq!(
            notifier.send(root, Channel::Line, "s", &long),
            Err("LINE_HTTP_401".to_owned())
        );
        let request = &line.requests()[0];
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let text = body["messages"][0]["text"].as_str().unwrap();
        assert_eq!(text.chars().count(), LINE_MAX_CHARS);
        assert!(text.ends_with(LINE_CUT));
    }
}
