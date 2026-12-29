//! Local HTTP servers standing in for J-Quants, the 日本銀行 API and LINE in unit tests.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex};
use std::thread;

/// A local HTTP server answering `GET <path>?<query>` from a table, keyed by the path and
/// the query without `api_key`; anything else is a 404, but a J-Quants `fins/summary` or
/// `fins/earnings-date` day without a route, which is answered with no disclosure, and a
/// request of what the Standard plan adds (`fetch::STANDARD_REQUESTS`) or of
/// `equities/investor-types` without a route, which is answered 403 (a plan that does not
/// serve it). A key's answers are given in order,
/// the last one repeatedly. It records every request head.
pub struct Mock {
    pub base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Mock {
    pub fn start(mut routes: HashMap<String, Vec<(u16, String)>>) -> Mock {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head = String::from_utf8(head).unwrap();
                let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
                log.lock().unwrap().push(head);
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let query: Vec<&str> = query
                    .split('&')
                    .filter(|p| !p.starts_with("api_key="))
                    .collect();
                let key = format!("{}?{}", path.trim_start_matches('/'), query.join("&"));
                let (status, body) = match routes.get_mut(&key) {
                    Some(answers) if answers.len() > 1 => answers.remove(0),
                    Some(answers) => answers[0].clone(),
                    None if key.starts_with("fins/summary?")
                        || key.starts_with("fins/earnings-date?") =>
                    {
                        (200, r#"{"data":[]}"#.to_owned())
                    }
                    None if key.starts_with("markets/margin-interest?")
                        || key.starts_with("markets/short-ratio?")
                        || key.starts_with("markets/short-sale-report?")
                        || key.starts_with("markets/margin-alert?")
                        || key.starts_with("indices/bars/daily?")
                        || key.starts_with("equities/investor-types?") =>
                    {
                        (403, "not in your plan".to_owned())
                    }
                    None => (404, format!("no route {key}")),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Mock { base, requests }
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// A local HTTP server that answers every request with `status` and `{}`, and records each
/// whole request (head and body): the LINE API in unit tests (the unix-only tests of
/// `notify`).
#[cfg(unix)]
pub struct Capture {
    pub base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

#[cfg(unix)]
impl Capture {
    pub fn start(status: u16) -> Capture {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..n]);
                }
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&request).into_owned());
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
            }
        });
        Capture { base, requests }
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}
