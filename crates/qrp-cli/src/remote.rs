//! The remote entry: a second, narrow door of the Service for a machine that reaches this Mac
//! over the tailnet (a cloud session that runs QQL and saves Strategies).
//!
//! `~/.qrp-rs/remote-entry` (one line: `<port> https://<host>[:<port>]`, the port being a
//! loopback port other than the Service's own) makes the Service listen on `127.0.0.1:<port>` as
//! well. `tailscale serve --https=<port of the origin>` forwards to it, and the tailnet's ACL
//! lets the cloud's tag reach that one port only, so the tag never reaches the screen's port
//! (every API, including credentials, data fetch and the Live account). Without the file there
//! is no second listener.
//!
//! A request on this door must name the origin's host (`Host`, and `Origin` when sent), and
//! may call only what [`allows`] lists: **everything else is refused until it is listed here**.
//! What it lists is computation and reading (QQL runs and their results, the Strategy list,
//! the rules) and a Strategy saved or deleted (a line that ends with `read-only` makes the
//! entry refuse those two). `POST /mcp` serves the Strategy tools of MCP the same way
//! (mcp.rs). Replacing a build (`update`/`rollback`/`start`/`stop`), credentials, settings,
//! data fetch, operations/Paper/Live, and the AI chat stay on `127.0.0.1:<screen port>`.
//! QQL runs are limited to [`HEAVY_LIMIT`] at a time, so the daily batch and the screen are
//! not starved. The door writes `logs/remote.log`: time, method, path, status and milliseconds.
//!
//! The origin is `https://<host>` (a `tailscale serve` in front: the tailnet's ACL is the access
//! control, by decision of the user) or `http://127.0.0.1:<port>` / `http://localhost:<port>`
//! (a client on this machine, the Windows side of WSL, or the near end of an `ssh -L`; the port
//! is the one the client names, which an `ssh -L` may make another than the entry's own).
//! `~/.qrp-rs/remote-token` (one line a person puts there, [`Token`]) makes every call on this
//! door carry `Authorization: Bearer <that line>`; without it the answer is 401. The file is
//! optional behind the tailnet and required for a loopback `http` origin, where nothing else
//! tells one local program from another. The token is never logged and never sent back.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::api;

/// The most QQL computations the remote entry runs at the same time.
pub const HEAVY_LIMIT: usize = 2;

/// The second listener's port and the one origin it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub port: u16,
    /// `host[:port]` of the origin (what `Host` must be).
    pub authority: String,
    /// The origin is `http://` on loopback (and so needs `remote-token`); otherwise `https://`.
    pub loopback: bool,
    /// The line ends with `read-only`: the entry computes and reads, and neither saves nor
    /// deletes a Strategy nor stops a sweep.
    pub read_only: bool,
}

impl Remote {
    /// Reads `remote-entry`. `service_port` is the screen's port, which the entry must not
    /// take.
    pub fn parse(text: &str, service_port: u16) -> Result<Remote, String> {
        let line = text.trim();
        let refuse = |why: &str| {
            format!(
                "remote-entry must be one line `<port> https://<host>[:<port>]` (or `<port> http://127.0.0.1:<port>` with a remote-token), with `read-only` after it for an entry that changes nothing (a loopback port other than the Service's {service_port}); {why}"
            )
        };
        let (port, origin) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| refuse("there are not two fields"))?;
        let port: u16 = port
            .parse()
            .ok()
            .filter(|port| *port >= 1024)
            .ok_or_else(|| refuse("the port is not 1024-65535"))?;
        if port == service_port {
            return Err(refuse("the port is the Service's own"));
        }
        let mut rest = origin.split_whitespace();
        let origin = rest.next().unwrap_or_default();
        let read_only = match rest.next() {
            None => false,
            Some("read-only") => true,
            Some(_) => return Err(refuse("the word after the origin is not `read-only`")),
        };
        if rest.next().is_some() {
            return Err(refuse("there is something after `read-only`"));
        }
        let (authority, loopback) = match origin.strip_prefix("http://") {
            Some(authority) => {
                let named = authority
                    .strip_prefix("127.0.0.1:")
                    .or_else(|| authority.strip_prefix("localhost:"))
                    .filter(|port| !port.starts_with('0'))
                    .and_then(|port| port.parse::<u16>().ok());
                if named.is_none() {
                    return Err(refuse(
                        "an http origin is http://127.0.0.1:<port> or http://localhost:<port>",
                    ));
                }
                (authority.to_owned(), true)
            }
            None => (
                api::public_authority(origin).map_err(|error| refuse(&error))?,
                false,
            ),
        };
        Ok(Remote {
            port,
            authority,
            loopback,
            read_only,
        })
    }

    /// The origin as a browser writes it in `Origin`.
    pub fn origin(&self) -> String {
        let scheme = if self.loopback { "http" } else { "https" };
        format!("{scheme}://{}", self.authority)
    }

    /// Whether `Host` (or the authority of an `Origin`) is this entry's origin.
    pub fn is_origin(&self, authority: &str) -> bool {
        authority.eq_ignore_ascii_case(&self.authority)
    }
}

/// The fewest characters of a `remote-token`: a line shorter than this is a word someone
/// could guess, not a token.
pub const TOKEN_MIN: usize = 32;
/// The most characters of a `remote-token` (it travels in a header of every call).
pub const TOKEN_MAX: usize = 512;

/// The line of `remote-token`. It has no `Debug` that shows it and is compared only by
/// [`Token::matches`].
#[derive(Clone)]
pub struct Token(Vec<u8>);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    /// Reads `remote-token`: one line of [`TOKEN_MIN`] to [`TOKEN_MAX`] visible ASCII
    /// characters without a space. The refusal never repeats the line.
    pub fn parse(text: &str) -> Result<Token, String> {
        let line = text.trim();
        let refuse = |why: &str| {
            format!(
                "remote-token must be one line of {TOKEN_MIN} to {TOKEN_MAX} letters, digits and signs without a space (for example the output of `openssl rand -hex 32`); {why}"
            )
        };
        if line.len() < TOKEN_MIN {
            return Err(refuse("it is shorter"));
        }
        if line.len() > TOKEN_MAX {
            return Err(refuse("it is longer"));
        }
        if !line.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(refuse(
                "it has a space, a line break or a character outside ASCII",
            ));
        }
        Ok(Token(line.as_bytes().to_vec()))
    }

    /// Whether `presented` is this token. The time taken depends on the length of `presented`
    /// only, not on where the two first differ.
    pub fn matches(&self, presented: &str) -> bool {
        let presented = presented.as_bytes();
        let mut differ = self.0.len() ^ presented.len();
        for (index, byte) in presented.iter().enumerate() {
            // Past the token's end the comparison goes on against its own bytes: the length
            // already differs, and the work stays the same.
            differ |= usize::from(byte ^ self.0[index % self.0.len()]);
        }
        differ == 0
    }
}

/// What the remote entry may call under `/api/` (the segments after `api/`): reading, QQL
/// computation and saving a Strategy. Default: refused. A route added later is refused here
/// until it is listed.
pub fn allows(method: &str, segments: &[&str]) -> bool {
    matches!(
        (method, segments),
        ("GET", ["health"] | ["rules"] | ["strategies"])
            | ("POST", ["strategies"] | ["strategies", _, "delete"])
            | ("POST", ["qql", "run"] | ["qql", "window"])
            | (
                "GET",
                ["qql", "results", _]
                    | ["qql", "runs", _]
                    | ["qql", "results", _, "charts"]
                    | ["qql", "results", _, "charts", _]
                    | ["qql", "runs", _, "charts"]
                    | ["qql", "runs", _, "charts", _]
            )
    )
}

/// Whether a call changes what is saved (a Strategy saved or deleted): refused on an entry
/// whose line ends with `read-only`.
pub fn changes(method: &str, segments: &[&str]) -> bool {
    matches!(
        (method, segments),
        ("POST", ["strategies"] | ["strategies", _, "delete"])
    )
}

/// Whether a call computes (and so counts against [`HEAVY_LIMIT`]).
pub fn is_heavy(method: &str, segments: &[&str]) -> bool {
    matches!(
        (method, segments),
        ("POST", ["qql", "run"] | ["qql", "window"])
    )
}

/// The number of heavy calls in flight; [`Gate::enter`] takes a place or refuses. The limit is
/// [`HEAVY_LIMIT`] unless [`Gate::limited`] gave another (the public demo's, public_demo.rs).
pub struct Gate {
    in_flight: AtomicUsize,
    limit: usize,
}

impl Default for Gate {
    fn default() -> Gate {
        Gate::limited(HEAVY_LIMIT)
    }
}

/// A place taken in the [`Gate`]; released when dropped.
pub struct Place<'a>(&'a AtomicUsize);

impl Gate {
    /// A gate that lets `limit` calls in at once.
    pub fn limited(limit: usize) -> Gate {
        Gate {
            in_flight: AtomicUsize::new(0),
            limit,
        }
    }

    pub fn enter(&self) -> Option<Place<'_>> {
        let mut now = self.in_flight.load(Ordering::Relaxed);
        loop {
            if now >= self.limit {
                return None;
            }
            match self
                .in_flight
                .compare_exchange(now, now + 1, Ordering::AcqRel, Ordering::Relaxed)
            {
                Ok(_) => return Some(Place(&self.in_flight)),
                Err(seen) => now = seen,
            }
        }
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_names_a_port_and_one_origin() {
        let remote = Remote::parse("8801 https://mac.tail1234.ts.net:8443\n", 8000).unwrap();
        assert_eq!(remote.port, 8801);
        assert_eq!(remote.authority, "mac.tail1234.ts.net:8443");
        assert!(remote.is_origin("MAC.tail1234.ts.net:8443"));
        assert!(!remote.is_origin("mac.tail1234.ts.net"));
        assert!(!remote.is_origin("127.0.0.1:8801"));
        assert!(!remote.loopback);
        assert_eq!(remote.origin(), "https://mac.tail1234.ts.net:8443");
        for bad in [
            "",
            "8801",
            "https://mac.ts.net:8443",
            "8000 https://mac.ts.net:8443",
            "80 https://mac.ts.net:8443",
            "8801 http://mac.ts.net:8443",
            "8801 https://127.0.0.1:8443",
            "8801 https://mac.ts.net/path",
            "x https://mac.ts.net:8443",
        ] {
            assert!(Remote::parse(bad, 8000).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_http_origin_is_loopback_with_the_port_the_client_names() {
        // The port of the origin is the client's (an `ssh -L` may forward another one).
        for (line, authority) in [
            ("8801 http://127.0.0.1:8801", "127.0.0.1:8801"),
            ("8801 http://localhost:9000 read-only", "localhost:9000"),
        ] {
            let remote = Remote::parse(line, 8000).unwrap();
            assert!(remote.loopback, "{line}");
            assert_eq!(remote.authority, authority);
            assert_eq!(remote.origin(), format!("http://{authority}"));
            assert!(remote.is_origin(authority));
            assert!(!remote.is_origin("127.0.0.1"), "{line}");
        }
        for bad in [
            "8801 http://127.0.0.1",
            "8801 http://127.0.0.1:",
            "8801 http://127.0.0.1:0801",
            "8801 http://127.0.0.1:99999",
            "8801 http://127.0.0.1:8801/mcp",
            "8801 http://127.0.0.2:8801",
            "8801 http://192.168.1.5:8801",
            "8801 http://mac.ts.net:8801",
            "8801 http://[::1]:8801",
        ] {
            let refused = Remote::parse(bad, 8000).unwrap_err();
            assert!(refused.contains("http origin"), "{bad}: {refused}");
        }
    }

    #[test]
    fn a_token_is_a_long_line_and_is_matched_whole() {
        let line = "0123456789abcdef0123456789abcdef";
        let token = Token::parse(&format!("{line}\n")).unwrap();
        assert!(token.matches(line));
        for other in [
            "",
            "0",
            "0123456789abcdef0123456789abcdeF",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ] {
            assert!(!token.matches(other), "{other:?}");
        }
        assert_eq!(format!("{token:?}"), "Token(..)");
        let long = "x".repeat(TOKEN_MAX);
        assert!(Token::parse(&long).is_ok());
        for bad in [
            String::new(),
            "short".to_owned(),
            "0123456789abcdef 0123456789abcdef".to_owned(),
            "0123456789abcdef\n0123456789abcdef".to_owned(),
            "0123456789abcdef0123456789abcdé".to_owned(),
            "x".repeat(TOKEN_MAX + 1),
        ] {
            let refused = Token::parse(&bad).unwrap_err();
            assert!(refused.starts_with("remote-token must be"), "{refused}");
            // The refusal says what is wrong without repeating the line.
            assert!(bad.len() < 8 || !refused.contains(bad.trim()), "{refused}");
        }
    }

    #[test]
    fn listed_calls_pass_and_everything_else_is_refused() {
        for (method, path) in [
            ("GET", "health"),
            ("GET", "rules"),
            ("GET", "strategies"),
            ("POST", "strategies"),
            ("POST", "strategies/s1/delete"),
            ("POST", "qql/run"),
            ("POST", "qql/window"),
            ("GET", "qql/results/r1"),
            ("GET", "qql/runs/r1"),
            ("GET", "qql/runs/r1/charts"),
            ("GET", "qql/runs/r1/charts/a.svg"),
        ] {
            let segments: Vec<&str> = path.split('/').collect();
            assert!(allows(method, &segments), "{method} {path}");
        }
        for (method, path) in [
            ("GET", "setup"),
            ("PUT", "setup/credentials/jquants"),
            ("GET", "earlier-homes"),
            ("GET", "updates"),
            ("PUT", "updates/settings"),
            ("POST", "updates/check"),
            ("POST", "setup/plans"),
            ("POST", "setup/jquants/check"),
            ("GET", "mcp"),
            ("POST", "strategies/s1/hide"),
            ("POST", "strategies/s1/delete/x"),
            ("POST", "strategies/runspec"),
            ("POST", "strategies/today"),
            ("GET", "accounts"),
            ("POST", "accounts"),
            ("GET", "providers"),
            ("POST", "providers/rescan"),
            ("POST", "providers/p1/approve"),
            ("POST", "providers/p1/settings"),
            ("POST", "providers/p1/check"),
            ("POST", "providers/p1/accounts"),
            ("POST", "providers/p1/read"),
            ("POST", "providers/p1/history"),
            ("POST", "providers/p1/data"),
            ("POST", "operations"),
            ("POST", "operations/o1/stop"),
            ("POST", "tradings"),
            ("POST", "practices"),
            ("POST", "notify/test"),
            ("POST", "features"),
            ("PUT", "strategies"),
            ("DELETE", "strategies"),
            ("GET", "qql/run"),
            ("POST", "qql/results/r1"),
        ] {
            let segments: Vec<&str> = path.split('/').collect();
            assert!(!allows(method, &segments), "{method} {path}");
        }
    }

    #[test]
    fn an_entry_whose_line_ends_with_read_only_changes_nothing() {
        let open = Remote::parse("8801 https://mac.tail1234.ts.net:8443\n", 8000).unwrap();
        assert!(!open.read_only);
        let closed =
            Remote::parse("8801 https://mac.tail1234.ts.net:8443 read-only\n", 8000).unwrap();
        assert!(closed.read_only);
        assert_eq!(closed.authority, "mac.tail1234.ts.net:8443");
        for bad in [
            "8801 https://mac.tail1234.ts.net:8443 readonly",
            "8801 https://mac.tail1234.ts.net:8443 save",
            "8801 https://mac.tail1234.ts.net:8443 read-only more",
        ] {
            let refused = Remote::parse(bad, 8000).unwrap_err();
            assert!(refused.contains("read-only"), "{bad}: {refused}");
        }
        // What such an entry refuses is what is saved or deleted; reading and computing stay.
        for (method, path) in [("POST", "strategies"), ("POST", "strategies/s1/delete")] {
            let segments: Vec<&str> = path.split('/').collect();
            assert!(
                changes(method, &segments) && allows(method, &segments),
                "{path}"
            );
        }
        for (method, path) in [
            ("GET", "strategies"),
            ("POST", "qql/run"),
            ("POST", "qql/window"),
        ] {
            let segments: Vec<&str> = path.split('/').collect();
            assert!(!changes(method, &segments), "{path}");
        }
    }

    #[test]
    fn computations_are_limited_to_a_few_at_a_time() {
        let gate = Gate::default();
        let first = gate.enter().unwrap();
        let second = gate.enter().unwrap();
        assert!(gate.enter().is_none());
        drop(first);
        let third = gate.enter().unwrap();
        assert!(gate.enter().is_none());
        drop((second, third));
        assert!(gate.enter().is_some());
        assert!(is_heavy("POST", &["qql", "run"]));
        assert!(!is_heavy("GET", &["qql", "runs", "r1"]));
    }
}
