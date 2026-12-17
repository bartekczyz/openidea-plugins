//! What to share: a local port, `host:port` or an http(s) URL.

use crate::messages::INVALID_TARGET;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
}

impl Scheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
}

impl Target {
    /// `host:port`, e.g. `localhost:5173`.
    pub fn label(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// `scheme://host:port`.
    pub fn origin(&self) -> String {
        format!("{}://{}", self.scheme.as_str(), self.label())
    }

    /// Whether it is a port on this machine.
    pub fn is_local(&self) -> bool {
        ["localhost", "127.0.0.1", "[::1]"].iter().any(|h| self.host.eq_ignore_ascii_case(h))
    }
}

/// Parses `5173`, `host:port`, `http://host[:port]` or `https://host[:port]`,
/// each with an optional trailing `/`.
pub fn parse(input: &str) -> Result<Target, String> {
    parse_target(input.trim()).ok_or_else(|| INVALID_TARGET.to_string())
}

/// Whether `input` names its scheme (`http://` or `https://`, lowercase as `parse` takes it).
pub(crate) fn names_scheme(input: &str) -> bool {
    let input = input.trim_start();
    input.starts_with("http://") || input.starts_with("https://")
}

fn parse_target(input: &str) -> Option<Target> {
    let input = input.strip_suffix('/').unwrap_or(input);
    if let Some(rest) = input.strip_prefix("http://") {
        return parse_authority(Scheme::Http, rest, true);
    }
    if let Some(rest) = input.strip_prefix("https://") {
        return parse_authority(Scheme::Https, rest, true);
    }
    if input.bytes().all(|b| b.is_ascii_digit()) {
        return Some(Target { scheme: Scheme::Http, host: "localhost".into(), port: parse_port(input)? });
    }
    parse_authority(Scheme::Http, input, false)
}

/// `host[:port]`; a missing port is only fine when `default_port` allows it.
fn parse_authority(scheme: Scheme, s: &str, default_port: bool) -> Option<Target> {
    let (host, port) = split_host_port(s)?;
    if !valid_host(host) {
        return None;
    }
    let port = match port {
        Some(p) => parse_port(p)?,
        None if default_port => scheme.default_port(),
        None => return None,
    };
    Some(Target { scheme, host: host.into(), port })
}

fn split_host_port(s: &str) -> Option<(&str, Option<&str>)> {
    if s.starts_with('[') {
        let end = s.find(']')?;
        let (host, rest) = s.split_at(end + 1);
        return match rest {
            "" => Some((host, None)),
            _ => Some((host, Some(rest.strip_prefix(':')?))),
        };
    }
    match s.split_once(':') {
        Some((host, port)) => Some((host, Some(port))),
        None => Some((s, None)),
    }
}

fn valid_host(host: &str) -> bool {
    match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(v6) => !v6.is_empty() && v6.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.'),
        None => !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'),
    }
}

fn parse_port(s: &str) -> Option<u16> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u16>().ok().filter(|p| *p != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(scheme: Scheme, host: &str, port: u16) -> Target {
        Target { scheme, host: host.into(), port }
    }

    #[test]
    fn bare_port() {
        assert_eq!(parse("5173"), Ok(t(Scheme::Http, "localhost", 5173)));
        assert_eq!(parse("  5173 "), Ok(t(Scheme::Http, "localhost", 5173)));
    }

    #[test]
    fn port_bounds() {
        assert_eq!(parse("1"), Ok(t(Scheme::Http, "localhost", 1)));
        assert_eq!(parse("65535"), Ok(t(Scheme::Http, "localhost", 65535)));
    }

    #[test]
    fn host_port() {
        assert_eq!(parse("myapp.local:3000"), Ok(t(Scheme::Http, "myapp.local", 3000)));
        assert_eq!(parse("127.0.0.1:80"), Ok(t(Scheme::Http, "127.0.0.1", 80)));
        assert_eq!(parse("[::1]:8080"), Ok(t(Scheme::Http, "[::1]", 8080)));
    }

    #[test]
    fn urls() {
        assert_eq!(parse("http://localhost:3000"), Ok(t(Scheme::Http, "localhost", 3000)));
        assert_eq!(parse("https://example.com:8443/"), Ok(t(Scheme::Https, "example.com", 8443)));
        assert_eq!(parse("http://[::1]:9"), Ok(t(Scheme::Http, "[::1]", 9)));
    }

    #[test]
    fn default_ports() {
        assert_eq!(parse("http://localhost"), Ok(t(Scheme::Http, "localhost", 80)));
        assert_eq!(parse("https://localhost/"), Ok(t(Scheme::Https, "localhost", 443)));
    }

    #[test]
    fn refusals() {
        for bad in [
            "0",
            "65536",
            "99999999999",
            "abc",
            "",
            "   ",
            "ftp://x:1",
            "http://x:1/path",
            "http://x:1?q=1",
            "http://u@x:1",
            "host:",
            ":80",
            "host:0",
            "host:70000",
            "host:ab",
            "localhost",
            "a b:80",
            "5173 1",
            "http://",
            "http://:80",
            "[]:80",
            "[::1]",
            "[::1",
            "[::1]x",
            "//x:1",
            "x:1//",
            "x_y:1",
        ] {
            assert_eq!(parse(bad), Err(INVALID_TARGET.into()), "{bad:?}");
        }
    }

    #[test]
    fn names_scheme_only_for_a_url() {
        for named in ["http://localhost:3000", "https://localhost:5173", "  https://x:1/ "] {
            assert!(names_scheme(named), "{named:?}");
        }
        for bare in ["5173", "localhost:5173", "[::1]:8080", "HTTPS://localhost:1", "ftp://x:1", "", "http:/x:1"] {
            assert!(!names_scheme(bare), "{bare:?}");
        }
    }

    #[test]
    fn label_and_origin() {
        let local = parse("5173").unwrap();
        assert_eq!(local.label(), "localhost:5173");
        assert_eq!(local.origin(), "http://localhost:5173");
        assert_eq!(parse("https://host:8443").unwrap().origin(), "https://host:8443");
    }
}
