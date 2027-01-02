//! Opening the screen to the home LAN (docs/spec/runtime.md §1.2, `lan-access`).
//!
//! Off by default: the Service binds `127.0.0.1` only. When `~/.qrp-rs/lan-access` lists
//! private networks (`192.168.1.0/24`), the Service also listens on the LAN and answers a peer
//! inside one of them, for what a family member does on the screen: look at the data, try
//! previews and QQL runs, chat with the AI, and save or delete Strategies, 分析指標 and Paper
//! Tradings. There is no login, so everything that touches credentials or money stays on the
//! machine's own `127.0.0.1` (credentials, the budget and other settings, fetch tasks, Live
//! accounts, the notification channels, and any API added later) unless it is named in
//! [`allows`]. A path not listed there is refused for a LAN peer.

use std::net::{IpAddr, Ipv4Addr};

/// The private IPv4 ranges (RFC 1918) a network in `lan-access` must sit inside, so a typo such
/// as `0.0.0.0/0` can not open the Service to the internet.
const PRIVATE: [(Ipv4Addr, u8); 3] = [
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Net {
    base: u32,
    prefix: u8,
}

impl Net {
    fn mask(prefix: u8) -> u32 {
        if prefix == 0 {
            0
        } else {
            u32::MAX << (32 - u32::from(prefix))
        }
    }

    fn contains(self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & Self::mask(self.prefix) == self.base
    }
}

/// The networks whose machines may use the Service over the LAN, and the port it listens on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lan {
    nets: Vec<Net>,
    port: u16,
}

impl Lan {
    /// Parses `lan-access`: one `a.b.c.d/len` per line; `#` starts a comment; blank lines are
    /// skipped. Every network must be written with its network address (`192.168.1.0/24`, not
    /// `192.168.1.5/24`) and lie inside a private range. An empty file is refused, so "on with
    /// nothing allowed" is never mistaken for "off".
    pub fn parse(text: &str, port: u16) -> Result<Lan, String> {
        let mut nets = Vec::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            nets.push(parse_net(line)?);
        }
        if nets.is_empty() {
            return Err("lan-access lists no network; write one like 192.168.1.0/24 per line, or remove the file".into());
        }
        Ok(Lan { nets, port })
    }

    /// Whether a peer address is inside one of the networks.
    pub fn allows_peer(&self, peer: IpAddr) -> bool {
        match peer {
            IpAddr::V4(ip) => self.nets.iter().any(|net| net.contains(ip)),
            IpAddr::V6(ip) => ip
                .to_ipv4_mapped()
                .is_some_and(|ip| self.nets.iter().any(|net| net.contains(ip))),
        }
    }

    /// Whether a `Host` header (or the authority of an `Origin`) names this machine the way a
    /// LAN user types it: the Service's port on an IPv4 address of an allowed network, or on a
    /// `<name>.local` name. Any other name is refused so a page that moved its own DNS name
    /// onto a LAN address (DNS rebinding) can not drive the Service.
    pub fn allows_authority(&self, authority: &str) -> bool {
        let authority = authority.to_ascii_lowercase();
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority.as_str(), None),
        };
        let port_ok = match port {
            Some(port) => {
                port.parse::<u16>().is_ok_and(|p| p == self.port) && !port.starts_with('0')
            }
            None => self.port == 80,
        };
        if !port_ok {
            return false;
        }
        match host.parse::<Ipv4Addr>() {
            Ok(ip) => self.nets.iter().any(|net| net.contains(ip)),
            Err(_) => is_local_name(host),
        }
    }

    /// The networks as written in the file, for `status` and the log.
    pub fn describe(&self) -> String {
        self.nets
            .iter()
            .map(|net| format!("{}/{}", Ipv4Addr::from(net.base), net.prefix))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn parse_net(line: &str) -> Result<Net, String> {
    let refuse = |why: &str| {
        format!("lan-access: {line:?}: {why} (write a private network like 192.168.1.0/24)")
    };
    let (address, prefix) = line.split_once('/').ok_or_else(|| refuse("no /length"))?;
    let address: Ipv4Addr = address
        .trim()
        .parse()
        .map_err(|_| refuse("not an IPv4 address"))?;
    let prefix: u8 = prefix
        .trim()
        .parse()
        .ok()
        .filter(|p| *p <= 32)
        .ok_or_else(|| refuse("the length must be 0..32"))?;
    let net = Net {
        base: u32::from(address) & Net::mask(prefix),
        prefix,
    };
    if net.base != u32::from(address) {
        return Err(refuse("host bits are set; write the network address"));
    }
    let private = PRIVATE.iter().any(|&(base, len)| {
        prefix >= len
            && Net {
                base: u32::from(base),
                prefix: len,
            }
            .contains(address)
    });
    if !private {
        return Err(refuse(
            "not inside 10.0.0.0/8, 172.16.0.0/12 or 192.168.0.0/16",
        ));
    }
    Ok(net)
}

/// `<label>[.<label>...].local`: a name the LAN's mDNS answers (what a Mac shows as
/// `Alices-MacBook-Air.local`), lower case here.
fn is_local_name(host: &str) -> bool {
    let Some(name) = host.strip_suffix(".local") else {
        return false;
    };
    !name.is_empty()
        && name.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// What a LAN peer may call under `/api/` (the segments after `api/`). Reading what the screen
/// shows, the computations (previews, QQL runs, today's judgement, the AI chat), and saving,
/// hiding or deleting Strategies, 分析指標 and Paper Tradings (and saving the AI's proposal).
/// Everything else is for `127.0.0.1` only, including anything added later until it is listed
/// here.
pub fn allows(method: &str, segments: &[&str]) -> bool {
    matches!(
        (method, segments),
        ("GET", ["health"] | ["setup"] | ["rules"] | ["consent"])
            | ("GET", ["handbook"] | ["handbook", "search"])
            | (
                "GET",
                ["features"] | ["features", "help"] | ["features", "context"]
            )
            | (
                "POST",
                ["features", "analyze"]
                    | ["features", "preview"]
                    | ["features", "preview", "evidence"]
            )
            | ("GET", ["strategies"])
            | (
                "POST",
                ["strategies", "analyze"]
                    | ["strategies", "preview"]
                    | ["strategies", "preview", "earliest"]
                    | ["strategies", "preview", "details"]
                    | ["strategies", "preview", "instrument"]
                    | ["strategies", "preview", "trace"]
                    | ["strategies", "preview", "charts"]
                    | ["strategies", "preview", "overview"]
                    | ["strategies", "instruments", "search"]
                    | ["strategies", "today"]
            )
            | ("POST", ["qql", "run"] | ["qql", "window"])
            | (
                "GET",
                ["qql", "results", _]
                    | ["qql", "runs", _]
                    | ["qql", "results", _, "charts"]
                    | ["qql", "results", _, "charts", _]
                    | ["qql", "runs", _, "charts"]
                    | ["qql", "runs", _, "charts", _]
                    | ["qql", "runs", _, "fx_day", _]
                    | ["qql", "runs", _, "fx_day", _, _]
            )
            // The currency screen, like the other screens (the user's decision, 2026-11-25).
            | (
                "GET",
                ["fx", "pairs"]
                    | ["fx", "bars", _, _, _, _]
                    | ["fx", "shapes", _, _]
                    | ["fx", "watch"]
                    | ["fx", "slippage", _, _, _]
                    | ["fx", "ticker"]
                    | ["fx", "live", _]
                    | ["fx", "stream"]
                    | ["fx", "live", _, "compare", _]
                    // The bars of seconds made of the rates written down, where the minute
                    // bars are shown (the user 2026-12-16); not the writing down itself.
                    | ["fx", "ticks", "bars", _, _, _, _]
                    | ["fx", "ticks", "held", _]
            )
            | ("POST", ["fx", "log"])
            | ("PUT", ["fx", "watch", _, _])
            | ("GET", ["reports", "latest"])
            | ("GET", ["tradings"] | ["tradings", _])
            | (
                "POST",
                ["features"]
                    | ["features", _, "versions", _, "hide"]
                    | ["strategies"]
                    | ["strategies", _, "delete"]
                    | ["tradings"]
                    | ["tradings", _, "stop"]
                    | ["tradings", _, "delete"]
            )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan() -> Lan {
        Lan::parse("# home\n192.168.1.0/24  # wifi\n\n10.0.5.0/24\n", 8000).unwrap()
    }

    #[test]
    fn parses_private_networks_only() {
        assert_eq!(lan().describe(), "192.168.1.0/24, 10.0.5.0/24");
        for refused in [
            "",
            "# nothing\n",
            "192.168.1.0",
            "192.168.1.0/33",
            "192.168.1.5/24",
            "0.0.0.0/0",
            "8.8.8.0/24",
            "192.168.0.0/15",
            "172.32.0.0/16",
            "192.168.1.0/x",
            "::1/128",
            "100.64.0.1/32",
        ] {
            assert!(Lan::parse(refused, 8000).is_err(), "{refused:?}");
        }
        assert!(Lan::parse("172.16.0.0/12\n192.168.1.7/32\n", 8000).is_ok());
    }

    #[test]
    fn peers_are_checked_against_the_networks() {
        let lan = lan();
        assert!(lan.allows_peer("192.168.1.20".parse().unwrap()));
        assert!(lan.allows_peer("10.0.5.9".parse().unwrap()));
        assert!(lan.allows_peer("::ffff:192.168.1.20".parse().unwrap()));
        assert!(!lan.allows_peer("192.168.2.20".parse().unwrap()));
        assert!(!lan.allows_peer("100.64.0.1".parse().unwrap()));
        assert!(!lan.allows_peer("8.8.8.8".parse().unwrap()));
        assert!(!lan.allows_peer("fe80::1".parse().unwrap()));
    }

    #[test]
    fn the_host_is_a_lan_address_or_a_local_name_on_the_service_port() {
        let lan = lan();
        for ok in [
            "192.168.1.5:8000",
            "10.0.5.1:8000",
            "alices-macbook-air.local:8000",
            "Alices-MacBook-Air.LOCAL:8000",
            "a.b.local:8000",
        ] {
            assert!(lan.allows_authority(ok), "{ok}");
        }
        for refused in [
            "192.168.1.5",
            "192.168.1.5:8001",
            "192.168.1.5:08000",
            "192.168.2.5:8000",
            "127.0.0.1:8000",
            "localhost:8000",
            "evil.example:8000",
            "evil.example.local.evil.com:8000",
            ".local:8000",
            "-a.local:8000",
            "a_b.local:8000",
            "192.168.1.5:8000@evil.example",
            "",
        ] {
            assert!(!lan.allows_authority(refused), "{refused}");
        }
    }

    #[test]
    fn a_lan_peer_uses_the_screen_but_not_credentials_settings_or_accounts() {
        for (method, path) in [
            ("GET", "health"),
            ("GET", "setup"),
            ("GET", "features"),
            ("GET", "strategies"),
            ("POST", "strategies/preview"),
            ("POST", "strategies/preview/details"),
            ("POST", "strategies/today"),
            ("POST", "qql/run"),
            ("GET", "qql/runs/abc"),
            ("GET", "qql/runs/abc/charts/1.png"),
            ("GET", "tradings"),
            ("GET", "tradings/t1"),
            ("GET", "reports/latest"),
            ("POST", "features"),
            ("POST", "features/f1/versions/1/hide"),
            ("POST", "strategies"),
            ("POST", "strategies/s1/delete"),
            ("POST", "tradings"),
            ("POST", "tradings/t1/stop"),
            ("POST", "tradings/t1/delete"),
        ] {
            let segments: Vec<&str> = path.split('/').collect();
            assert!(allows(method, &segments), "{method} {path}");
        }
        for (method, path) in [
            ("PUT", "setup/credentials/jquants"),
            ("PUT", "setup/settings"),
            ("POST", "setup/plans"),
            ("POST", "setup/plans/p1/confirm"),
            ("POST", "setup/jquants/check"),
            ("POST", "setup/tasks/1/cancel"),
            ("PUT", "setup/jquants/daily"),
            ("GET", "mcp"),
            ("GET", "earlier-homes"),
            ("GET", "updates"),
            ("PUT", "updates/settings"),
            ("POST", "updates/check"),
            ("GET", "accounts"),
            ("POST", "accounts"),
            ("POST", "accounts/a1/check"),
            ("GET", "notify"),
            ("PUT", "notify/line"),
            ("POST", "notify/test"),
            ("PUT", "tradings"),
            // The practice is the machine's own for now (docs/spec/practice.md §7).
            ("GET", "practices"),
            ("POST", "practices"),
            ("POST", "practices/p1/decide"),
            ("POST", "practices/p1/estimate"),
            ("DELETE", "strategies/s1"),
            ("POST", "strategies/s1/other"),
            ("POST", "tradings/t1/start"),
            ("GET", "orders"),
            ("POST", "orders"),
            ("POST", "qql/sweeps"),
            ("GET", "qql/sweeps/1/rows"),
            ("POST", "qql/sweeps/1/cancel"),
            ("GET", "strategies/preview"),
            ("POST", "health"),
            ("GET", ""),
        ] {
            let segments: Vec<&str> = path.split('/').collect();
            assert!(!allows(method, &segments), "{method} {path}");
        }
    }
}
