//! Cloudflare quick tunnels through `cloudflared`.

use crate::provider::{HostOnly, Launch, Provider, ProviderId, Stream};
use crate::target::{Scheme, Target};
use crate::tunnel::Visibility;
use openidea_plugin::host::Command;

pub struct Cloudflare;

const HOST_SUFFIX: &str = ".trycloudflare.com";

impl Cloudflare {
    /// The `cloudflared` command that publishes `target`. A local https server has a
    /// self-signed or mkcert certificate, so its certificate is not checked.
    pub fn command(&self, target: &Target) -> Command {
        let command = Command::new(self.program()).args(["tunnel", "--no-autoupdate"]);
        let command = if target.scheme == Scheme::Https && target.is_local() {
            command.args(["--no-tls-verify"])
        } else {
            command
        };
        command.args(["--url", &target.origin()])
    }

    /// Publishing `target` needs no setup.
    pub fn launch(&self, target: &Target) -> Box<dyn Launch> {
        Box::new(HostOnly(self.command(target)))
    }
}

/// Where `cloudflared` looks for its config.
pub const CONFIG_DIRS: [&str; 5] =
    ["~/.cloudflared", "~/.cloudflare-warp", "~/cloudflare-warp", "/etc/cloudflared", "/usr/local/etc/cloudflared"];
pub const CONFIG_FILES: [&str; 2] = ["config.yml", "config.yaml"];

impl Provider for Cloudflare {
    fn id(&self) -> ProviderId {
        ProviderId::Cloudflare
    }

    fn name(&self) -> &'static str {
        "Cloudflare"
    }

    fn summary(&self) -> &'static str {
        "Free, no account. A new random URL each start."
    }

    fn program(&self) -> &'static str {
        "cloudflared"
    }

    fn install_url(&self) -> &'static str {
        "https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/"
    }

    fn url_stream(&self) -> Stream {
        Stream::Stderr
    }

    fn visibilities(&self) -> &'static [Visibility] {
        &[Visibility::Public]
    }

    fn parse_url(&self, line: &str) -> Option<String> {
        line.trim().match_indices("https://").find_map(|(i, m)| quick_tunnel_url(&line.trim()[i + m.len()..]))
    }

    /// An origin error whose response starts with a TLS alert record (`\x15\x03`), escaped
    /// once or, as the console logger quotes the error again, twice.
    fn tls_origin(&self, line: &str) -> bool {
        line.contains("malformed HTTP response") && (line.contains(r"\x15\x03") || line.contains(r"\\x15\\x03"))
    }
}

/// `<label>.trycloudflare.com` at the start of `s`, as an https URL.
fn quick_tunnel_url(s: &str) -> Option<String> {
    let label_len = s.bytes().take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-').count();
    let (label, rest) = s.split_at(label_len);
    let after = rest.strip_prefix(HOST_SUFFIX)?;
    let continues = after.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    (!label.is_empty() && !continues).then(|| format!("https://{label}{HOST_SUFFIX}"))
}

/// Whether a cloudflared config defines `ingress:` rules (a top-level key).
pub fn has_ingress_rules(yaml: &str) -> bool {
    yaml.lines().any(|line| {
        let content = line.split('#').next().unwrap_or("");
        content.strip_prefix("ingress:").is_some_and(|rest| rest.trim().is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::parse;

    const FIXTURE: &str = include_str!("../tests/fixtures/cloudflared-quick-tunnel.stderr");
    const TLS_ORIGIN: &str = include_str!("../tests/fixtures/cloudflared-tls-origin.stderr");

    #[test]
    fn a_tls_answer_to_plain_http_is_a_tls_origin() {
        let found: Vec<bool> = TLS_ORIGIN.lines().map(|l| Cloudflare.tls_origin(l)).collect();
        assert_eq!(found, [true, true, false]);
        // The error value quoted once, as cloudflared's JSON logger writes it.
        let once =
            r#"ERR error="malformed HTTP response \"\x15\x03\x01\x00\x02\x02\"" originService=http://localhost:5173"#;
        assert!(Cloudflare.tls_origin(once));
    }

    #[test]
    fn other_origin_errors_are_not_a_tls_origin() {
        for line in [
            r#"ERR error="malformed HTTP response \"SSH-2.0-OpenSSH_9.6\"" originService=http://localhost:22"#,
            r#"ERR error="\x15\x03 connection reset by peer""#,
            "INF Registered tunnel connection connIndex=0",
            "",
        ] {
            assert!(!Cloudflare.tls_origin(line), "{line}");
        }
        assert!(!crate::provider::provider(ProviderId::Tailscale).tls_origin(TLS_ORIGIN.lines().next().unwrap()));
    }

    fn url(line: &str) -> Option<String> {
        Cloudflare.parse_url(line)
    }

    #[test]
    fn command_line() {
        let c = Cloudflare.command(&parse("5173").unwrap());
        assert_eq!(c.program, "cloudflared");
        assert_eq!(c.args, ["tunnel", "--no-autoupdate", "--url", "http://localhost:5173"]);
        assert!(c.env.is_empty());
    }

    #[test]
    fn launch_is_the_host_command_only() {
        let target = parse("5173").unwrap();
        let mut launch = Cloudflare.launch(&target);
        assert_eq!(launch.next(None), Ok(crate::provider::Step::Host(Cloudflare.command(&target))));
        assert_eq!(launch.remote_id(), None);
    }

    #[test]
    fn command_line_for_a_remote_https_target() {
        let c = Cloudflare.command(&parse("https://host:8443").unwrap());
        assert_eq!(c.args, ["tunnel", "--no-autoupdate", "--url", "https://host:8443"]);
    }

    #[test]
    fn a_local_https_target_skips_certificate_checks() {
        for (target, origin) in
            [("https://localhost:5173", "https://localhost:5173"), ("https://[::1]:8443/", "https://[::1]:8443")]
        {
            let c = Cloudflare.command(&parse(target).unwrap());
            assert_eq!(c.args, ["tunnel", "--no-autoupdate", "--no-tls-verify", "--url", origin]);
        }
        let http = Cloudflare.command(&parse("http://127.0.0.1:3000").unwrap());
        assert_eq!(http.args, ["tunnel", "--no-autoupdate", "--url", "http://127.0.0.1:3000"]);
    }

    #[test]
    fn metadata() {
        assert_eq!(Cloudflare.id(), ProviderId::Cloudflare);
        assert_eq!(Cloudflare.url_stream(), Stream::Stderr);
        assert!(Cloudflare.install_url().starts_with("https://developers.cloudflare.com/"));
    }

    #[test]
    fn fixture_yields_the_tunnel_url_only() {
        let urls: Vec<String> = FIXTURE.lines().filter_map(url).collect();
        assert_eq!(urls, ["https://seasonal-deck-organisms-sf.trycloudflare.com"]);
        for noise in ["website-terms", "developers.cloudflare.com", "Requesting new quick Tunnel"] {
            let line = FIXTURE.lines().find(|l| l.contains(noise)).unwrap();
            assert_eq!(url(line), None, "{noise}");
        }
    }

    #[test]
    fn parses_url_in_a_box_line() {
        let line = "2026-12-17T10:00:01Z INF |  https://abc-123.trycloudflare.com      |";
        assert_eq!(url(line).as_deref(), Some("https://abc-123.trycloudflare.com"));
        assert_eq!(url("  https://a.trycloudflare.com  ").as_deref(), Some("https://a.trycloudflare.com"));
    }

    #[test]
    fn finds_a_later_url_on_the_line() {
        let line = "see https://example.com then https://x1.trycloudflare.com";
        assert_eq!(url(line).as_deref(), Some("https://x1.trycloudflare.com"));
    }

    #[test]
    fn ignores_a_path_or_port_after_the_host() {
        assert_eq!(url("https://a-b.trycloudflare.com/path").as_deref(), Some("https://a-b.trycloudflare.com"));
        assert_eq!(url("https://a-b.trycloudflare.com:443").as_deref(), Some("https://a-b.trycloudflare.com"));
    }

    #[test]
    fn refuses_lookalike_hosts() {
        for bad in [
            "https://api.trycloudflare.com.evil.com",
            "https://a.b.trycloudflare.com",
            "https://a.trycloudflare.com.",
            "https://a.trycloudflare.comx",
            "https://a.trycloudflare.com-x",
            "https://.trycloudflare.com",
            "https://trycloudflare.com",
            "https://A.trycloudflare.com",
            "http://a.trycloudflare.com",
            "a.trycloudflare.com",
            "",
        ] {
            assert_eq!(url(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn ingress_at_column_zero() {
        assert!(has_ingress_rules("tunnel: abc\ningress:\n  - service: http_status:404\n"));
        assert!(has_ingress_rules("ingress:   \n"));
        assert!(has_ingress_rules("ingress: # rules\n  - service: x"));
    }

    #[test]
    fn ingress_commented_out() {
        assert!(!has_ingress_rules("# ingress:\n  # ingress:\n"));
    }

    #[test]
    fn ingress_nested_is_not_a_rule_list() {
        assert!(!has_ingress_rules("warp-routing:\n  ingress:\n"));
        assert!(!has_ingress_rules(" ingress:\n"));
    }

    #[test]
    fn ingress_absent() {
        assert!(!has_ingress_rules(""));
        assert!(!has_ingress_rules("tunnel: abc\ncredentials-file: /x.json\n"));
        assert!(!has_ingress_rules("ingress: inline\n"));
        assert!(!has_ingress_rules("ingresses:\n"));
    }

    #[test]
    fn config_locations() {
        assert_eq!(CONFIG_DIRS.len(), 5);
        assert_eq!(CONFIG_FILES, ["config.yml", "config.yaml"]);
    }
}
