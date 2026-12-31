//! A minimal HTTP/1.1 server side over `std::net`: one request per connection, answered with
//! `Connection: close`. Request heads are limited to 8 KiB and bodies to 64 KiB, and the whole
//! request must arrive within 10 seconds, so a client that sends slowly does not hold its
//! thread. A streamed response (NDJSON) has no `Content-Length`; its body ends when the
//! connection closes.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// The sha256 (base64) of the one inline script of the screen (`frontend/index.html`: it puts
/// the chosen theme on before the first paint). A test keeps it equal to that file.
const THEME_SCRIPT_HASH: &str = "CpiJI1kuGlVeg99p7sgu3dUCU2FkDSKrcumwQXwP/ls=";

/// Sent with every response: no sniffing; no other site may frame the screen (a framed screen
/// would let that site lead the user's clicks); and the page loads and reaches only this
/// Service. Scripts are the built files and the theme script; styles also come inline (the
/// script editor adds `<style>` elements); images also as `data:` (cursors, a chart shown in a
/// conversation). Nothing is fetched from, or sent to, another origin.
fn security_headers() -> String {
    format!(
        "X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self'; script-src 'self' 'sha256-{THEME_SCRIPT_HASH}'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'\r\n"
    )
}
/// How long the whole request (head and body) may take to arrive.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 64 * 1024;
const STREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Request {
    /// The address the connection came from; unknown counts as not loopback (never trusted).
    pub peer: IpAddr,
    pub method: String,
    /// The path without the query.
    pub path: String,
    /// The query after `?` (empty when there is none), as sent.
    pub query: String,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub content_type: Option<String>,
    /// What follows `Bearer ` in `Authorization` (the remote entry's token, remote.rs). Never
    /// logged and never sent back.
    pub bearer: Option<String>,
    /// Whether the request names a proxy that handed it on (`Forwarded`, `X-Forwarded-*`,
    /// `X-Real-IP`, `Tailscale-*`): a reverse proxy on this machine writes these, and a page
    /// opened at this machine's own screen never has them.
    pub forwarded: bool,
    /// Whether `Accept-Encoding` names `gzip`.
    pub accepts_gzip: bool,
    pub body: Vec<u8>,
}

impl Request {
    /// Whether a built file is sent as its gzipped copy (`.gz` beside it, made by the build): to
    /// a request from another machine, or one handed on by a proxy on this machine (`tailscale
    /// serve`), whose bytes cross a network. A page of this machine's own screen gets the file as
    /// it is: opening the copy would only cost time.
    pub fn gzip(&self) -> bool {
        self.accepts_gzip && (self.forwarded || !self.peer.is_loopback())
    }
}

/// Writes a streamed body to the connection; an error (the client went away) ends it.
pub type Stream = Box<dyn FnOnce(&mut dyn Write) + Send>;

pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// Whether a browser may keep the response (built assets) or must ask again (the rest).
    pub cacheable: bool,
    /// Whether `body` is gzipped (a built file sent as its `.gz`, `Request::gzip`).
    pub gzipped: bool,
    /// A body written after the head instead of `body`.
    pub stream: Option<Stream>,
    /// Seconds to wait before asking again (`Retry-After`), for an answer that says "not yet".
    pub retry_after: Option<u32>,
}

impl Response {
    pub fn json(status: u16, value: &Value) -> Response {
        Response {
            status,
            content_type: "application/json",
            body: value.to_string().into_bytes(),
            cacheable: false,
            gzipped: false,
            stream: None,
            retry_after: None,
        }
    }

    /// A 200 `application/x-ndjson` response whose lines `write` produces.
    pub fn ndjson(write: Stream) -> Response {
        Response {
            status: 200,
            content_type: "application/x-ndjson",
            body: Vec::new(),
            cacheable: false,
            gzipped: false,
            stream: Some(write),
            retry_after: None,
        }
    }

    /// A 200 `text/event-stream` response (server-sent events) whose events `write` produces.
    pub fn event_stream(write: Stream) -> Response {
        Response {
            content_type: "text/event-stream",
            ..Response::ndjson(write)
        }
    }

    /// The same answer with `Retry-After: <seconds>`.
    pub fn retrying_after(self, seconds: u32) -> Response {
        Response {
            retry_after: Some(seconds),
            ..self
        }
    }

    /// `{"error": {"code": ..., "message": ...}}`. Messages never carry an API key.
    pub fn error(status: u16, code: &str, message: &str) -> Response {
        Response::json(
            status,
            &json!({"error": {"code": code, "message": message}}),
        )
    }
}

thread_local! {
    /// The socket of the request this thread is answering (see [`watch_peer`]).
    static PEER: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// Marks `stream` as the one the request of this thread came on, until the guard is dropped, so that a job that waited for its
/// turn can ask whether the peer is still there ([`peer_gone`]). The guard must not outlive the stream.
#[cfg(unix)]
pub fn watch_peer(stream: &TcpStream) -> PeerGuard {
    use std::os::fd::AsRawFd;
    PEER.with(|peer| peer.set(Some(stream.as_raw_fd())));
    PeerGuard
}

/// No peer is watched on this platform: a request whose peer went is answered all the same.
#[cfg(not(unix))]
pub fn watch_peer(_stream: &TcpStream) -> PeerGuard {
    PeerGuard
}

/// See [`watch_peer`].
pub struct PeerGuard;

impl Drop for PeerGuard {
    fn drop(&mut self) {
        PEER.with(|peer| peer.set(None));
    }
}

/// Whether the peer of the request this thread is answering has closed or reset the connection (it gave the request up: a screen
/// that moved on aborted it). Looks without reading or waiting; `false` when no peer is watched, when it cannot be told, and
/// on a platform without the look. A request is one per connection, so a byte waiting is not a close.
#[cfg(unix)]
pub fn peer_gone() -> bool {
    let Some(fd) = PEER.with(std::cell::Cell::get) else {
        return false;
    };
    let mut byte = 0_u8;
    // SAFETY: `fd` is the socket of the request this thread is answering, open until the guard of `watch_peer` is dropped;
    // `byte` is one writable byte; MSG_PEEK leaves what is there in the socket.
    let read = unsafe {
        libc::recv(
            fd,
            (&raw mut byte).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    match read {
        0 => true,
        n if n > 0 => false,
        _ => matches!(
            std::io::Error::last_os_error().kind(),
            ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
                | ErrorKind::NotConnected
                | ErrorKind::TimedOut
        ),
    }
}

#[cfg(not(unix))]
pub fn peer_gone() -> bool {
    false
}

/// Reads one request. `Err` carries the response for a request that could not be read.
pub fn read_request(stream: &mut TcpStream) -> Result<Request, Response> {
    read_request_within(stream, REQUEST_TIMEOUT)
}

fn read_request_within(stream: &mut TcpStream, limit: Duration) -> Result<Request, Response> {
    let bad = |message: &str| Response::error(400, "BAD_REQUEST", message);
    let deadline = Instant::now() + limit;
    // Each read waits at most until the deadline, so dripping bytes cannot extend it.
    let read = |stream: &mut TcpStream, chunk: &mut [u8]| {
        let left = deadline.saturating_duration_since(Instant::now());
        let timeout =
            || Response::error(408, "REQUEST_TIMEOUT", "the request did not arrive in time");
        if left.is_zero() {
            return Err(timeout());
        }
        stream
            .set_read_timeout(Some(left.min(IO_TIMEOUT)))
            .map_err(|_| bad("socket"))?;
        stream.read(chunk).map_err(|error| match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => timeout(),
            _ => bad("read"),
        })
    };
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Err(bad("request head too large"));
        }
        let n = read(stream, &mut chunk)?;
        if n == 0 {
            return Err(bad("incomplete request"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| bad("request head"))?;
    let mut lines = head.split("\r\n");
    let mut parts = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(_version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(bad("request line"));
    };
    let mut request = Request {
        peer: stream
            .peer_addr()
            .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |addr| addr.ip()),
        method: method.to_owned(),
        path: target.split('?').next().unwrap_or_default().to_owned(),
        query: target.split_once('?').map_or("", |(_, q)| q).to_owned(),
        host: None,
        origin: None,
        content_type: None,
        bearer: None,
        forwarded: false,
        accepts_gzip: false,
        body: Vec::new(),
    };
    let mut length = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(bad("header"));
        };
        let value = value.trim().to_owned();
        let name = name.trim().to_ascii_lowercase();
        request.forwarded |= name == "forwarded"
            || name == "x-real-ip"
            || name.starts_with("x-forwarded-")
            || name.starts_with("tailscale-");
        match name.as_str() {
            "host" => request.host = Some(value),
            "origin" => request.origin = Some(value),
            "content-type" => request.content_type = Some(value),
            "authorization" => {
                request.bearer = value
                    .split_once(' ')
                    .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
                    .map(|(_, token)| token.trim().to_owned())
            }
            "accept-encoding" => {
                request.accepts_gzip = value.split(',').any(|coding| {
                    let mut parts = coding.split(';');
                    let name = parts.next().unwrap_or_default().trim();
                    // `gzip;q=0` refuses it.
                    let refused = parts.any(|p| {
                        p.trim()
                            .strip_prefix("q=")
                            .and_then(|q| q.trim().parse::<f32>().ok())
                            == Some(0.0)
                    });
                    name.eq_ignore_ascii_case("gzip") && !refused
                })
            }
            "content-length" => length = value.parse().map_err(|_| bad("content-length"))?,
            "transfer-encoding" => return Err(bad("transfer-encoding is not supported")),
            _ => {}
        }
    }
    if length > MAX_BODY {
        return Err(Response::error(
            413,
            "PAYLOAD_TOO_LARGE",
            "request body too large",
        ));
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < length {
        let n = read(stream, &mut chunk)?;
        if n == 0 {
            return Err(bad("incomplete body"));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    request.body = body;
    Ok(request)
}

/// Writes the response; a gzipped body (`Response::gzipped`) says so.
pub fn write_response(stream: &mut TcpStream, response: Response) -> std::io::Result<()> {
    let reason = match response.status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    // A client that stops reading must not hold the thread.
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    // The built files are named by their content (`assets/index-<hash>.js`): a new build has new
    // names, so a browser keeps them without asking again.
    let cache = if response.cacheable {
        "max-age=31536000, immutable"
    } else {
        "no-store"
    };
    let retry = response
        .retry_after
        .map(|seconds| format!("Retry-After: {seconds}\r\n"))
        .unwrap_or_default();
    if let Some(body) = response.stream {
        write!(
            stream,
            "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\n{retry}Cache-Control: {cache}\r\n{}Connection: close\r\n\r\n",
            response.status,
            response.content_type,
            security_headers(),
        )?;
        stream.flush()?;
        // A reader that stops reading must not hold the stream (and its Preview) forever.
        stream.set_write_timeout(Some(STREAM_WRITE_TIMEOUT))?;
        body(stream);
        return stream.flush();
    }
    let encoding = if response.gzipped {
        "Content-Encoding: gzip\r\n"
    } else {
        ""
    };
    write!(
        stream,
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{encoding}{retry}Vary: Accept-Encoding\r\nCache-Control: {cache}\r\n{}Connection: close\r\n\r\n",
        response.status,
        response.content_type,
        response.body.len(),
        security_headers(),
    )?;
    stream.write_all(&response.body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    /// The hash in the policy is the hash of the inline script the screen is built from: a
    /// change to that script without this constant would stop the theme being put on.
    #[test]
    fn the_policy_allows_exactly_the_screens_inline_script() {
        let page = include_str!("../../../frontend/index.html");
        let scripts: Vec<&str> = page
            .split("<script>")
            .skip(1)
            .map(|rest| rest.split("</script>").next().unwrap())
            .collect();
        assert_eq!(scripts.len(), 1, "one inline script");
        let hex = qrp_provider::manifest::fingerprint(scripts[0].as_bytes());
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|k| u8::from_str_radix(&hex[k..k + 2], 16).unwrap())
            .collect();
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut base64 = String::new();
        for chunk in bytes.chunks(3) {
            let n =
                chunk.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
            for k in 0..4 {
                base64.push(if k <= chunk.len() {
                    TABLE[(n >> (18 - 6 * k)) as usize & 63] as char
                } else {
                    '='
                });
            }
        }
        assert_eq!(base64, super::THEME_SCRIPT_HASH);
        assert!(super::security_headers().contains(&format!("'sha256-{base64}'")));
    }

    use std::net::{Ipv4Addr, TcpListener};
    use std::thread;

    use super::*;

    /// A client that sends `parts` with `pause` between them, then waits; the server's read.
    fn read_from(
        parts: &'static [&'static str],
        pause: Duration,
        limit: Duration,
    ) -> Result<Request, Response> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            for part in parts {
                if stream.write_all(part.as_bytes()).is_err() {
                    return;
                }
                thread::sleep(pause);
            }
            // Wait until the server closes the connection.
            let _ = stream.set_read_timeout(Some(limit * 2));
            let _ = stream.read(&mut [0u8; 1024]);
        });
        let (mut stream, _) = listener.accept().unwrap();
        let read = read_request_within(&mut stream, limit);
        drop(stream);
        client.join().unwrap();
        read
    }

    #[test]
    fn a_request_reads_its_head_and_body() {
        let request = read_from(
            &[
                "POST /api/x?q=1 HTTP/1.1\r\nHost: 127.0.0.1\r\n",
                "Content-Length: 2\r\n\r\n{}",
            ],
            Duration::from_millis(10),
            Duration::from_secs(5),
        )
        .unwrap_or_else(|r| panic!("{}", String::from_utf8_lossy(&r.body)));
        assert_eq!(
            (request.method.as_str(), request.path.as_str()),
            ("POST", "/api/x")
        );
        assert_eq!(request.body, b"{}");
        assert!(!request.forwarded);
    }

    /// Any header a reverse proxy writes about the request it hands on marks the request.
    #[test]
    fn a_request_a_proxy_handed_on_is_marked() {
        const HEADS: [&[&str]; 5] = [
            &["GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Forwarded-For: 100.64.0.9\r\n\r\n"],
            &["GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nx-forwarded-proto: https\r\n\r\n"],
            &["GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nForwarded: for=100.64.0.9\r\n\r\n"],
            &["GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Real-IP: 100.64.0.9\r\n\r\n"],
            &["GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nTailscale-User-Name: a\r\n\r\n"],
        ];
        for head in HEADS {
            let request = read_from(head, Duration::ZERO, Duration::from_secs(5))
                .unwrap_or_else(|r| panic!("{}", String::from_utf8_lossy(&r.body)));
            assert!(request.forwarded, "{head:?}");
        }
    }

    #[test]
    fn a_request_that_drips_in_ends_at_the_deadline() {
        // Each part arrives well within the per-read wait, but the whole request does not
        // arrive within the limit (slowloris).
        let parts: &'static [&'static str] = &["G", "E", "T", " ", "/", " ", "H", "T", "T", "P"];
        let started = Instant::now();
        let refused = read_from(
            parts,
            Duration::from_millis(100),
            Duration::from_millis(400),
        )
        .err()
        .expect("refused");
        assert_eq!(refused.status, 408);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_silent_body_ends_at_the_deadline() {
        let refused = read_from(
            &["PUT / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 10\r\n\r\n{"],
            Duration::ZERO,
            Duration::from_millis(300),
        )
        .err()
        .expect("refused");
        assert_eq!(refused.status, 408);
    }

    #[test]
    fn chunked_bodies_and_oversized_heads_are_refused() {
        let chunked = read_from(
            &["POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n"],
            Duration::ZERO,
            Duration::from_secs(5),
        );
        assert_eq!(chunked.err().map(|r| r.status), Some(400));
        let big: &'static str = Box::leak(
            format!("GET / HTTP/1.1\r\nX: {}\r\n", "a".repeat(MAX_HEAD + 1)).into_boxed_str(),
        );
        let parts: &'static [&'static str] = Box::leak(vec![big].into_boxed_slice());
        let head = read_from(parts, Duration::ZERO, Duration::from_secs(5));
        assert_eq!(head.err().map(|r| r.status), Some(400));
    }

    /// `Accept-Encoding` is read; gzip goes only to a request that crossed a network.
    #[test]
    fn gzip_is_for_a_request_that_crossed_a_network() {
        let read = |head: &'static str| {
            let parts: &'static [&'static str] = Box::leak(vec![head].into_boxed_slice());
            read_from(parts, Duration::ZERO, Duration::from_secs(5))
                .unwrap_or_else(|r| panic!("{}", String::from_utf8_lossy(&r.body)))
        };
        let local =
            read("GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: gzip, deflate, br\r\n\r\n");
        assert!(local.accepts_gzip);
        assert!(!local.gzip(), "this machine's own screen");
        let proxied = read(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: br, GZIP;q=0.5\r\nX-Forwarded-For: 100.64.0.9\r\n\r\n",
        );
        assert!(proxied.gzip(), "handed on by tailscale serve");
        let refused = read(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: gzip;q=0\r\nX-Real-IP: 100.64.0.9\r\n\r\n",
        );
        assert!(!refused.gzip());
        let none = read("GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Real-IP: 100.64.0.9\r\n\r\n");
        assert!(!none.gzip());
    }

    /// A gzipped body says so; the built files are kept for good.
    #[test]
    fn a_gzipped_body_says_so() {
        let send = |response: Response| {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                write_response(&mut stream, response).unwrap();
            });
            let mut got = Vec::new();
            TcpStream::connect(addr)
                .unwrap()
                .read_to_end(&mut got)
                .unwrap();
            server.join().unwrap();
            let at = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            String::from_utf8(got[..at].to_vec()).unwrap()
        };
        let file = |gzipped| Response {
            status: 200,
            content_type: "text/javascript; charset=utf-8",
            body: vec![b'x'; 10],
            cacheable: true,
            gzipped,
            stream: None,
            retry_after: None,
        };
        let head = send(file(true));
        assert!(head.contains("Content-Encoding: gzip\r\n"), "{head}");
        assert!(head.contains("Vary: Accept-Encoding\r\n"));
        assert!(head.contains("Cache-Control: max-age=31536000, immutable\r\n"));
        assert!(!send(file(false)).contains("Content-Encoding"));
        let api = send(Response::error(404, "NOT_FOUND", "no"));
        assert!(api.contains("Cache-Control: no-store\r\n"), "{api}");
        assert!(!api.contains("Retry-After"), "{api}");
        let later = send(Response::error(503, "NOT_YET", "wait").retrying_after(2));
        assert!(
            later.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "{later}"
        );
        assert!(later.contains("Retry-After: 2\r\n"), "{later}");
    }
}
