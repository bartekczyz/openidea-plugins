//! Tailscale serve and Funnel through the `tailscale` CLI: command lines, ports and output parsing.

use crate::messages::{self, PUBLIC_LINK_NOTE, TAILNET_LINK_NOTE, TAILSCALE_NOTE};
use crate::provider::{Launch, Provider, ProviderId, Step, Stream};
use crate::target::{Scheme, Target};
use crate::tunnel::Visibility;
use openidea_plugin::host::Command;

pub struct Tailscale;

pub const PROGRAM: &str = "tailscale";
/// The HTTPS ports Funnel allows.
const FUNNEL_PORTS: [u16; 3] = [443, 8443, 10000];
const NOT_RUNNING: [&str; 5] = [
    "Failed to connect to local Tailscale daemon",
    "failed to connect to local Tailscale service",
    "Tailscale is stopped.",
    "Logged out.",
    "Machine is not yet approved",
];
const BUSY: &str = "listener already exists for port ";
const NEEDS_ENABLING: [&str; 2] = ["\"funnel\" node attribute not set", "HTTPS must be enabled"];

impl Provider for Tailscale {
    fn id(&self) -> ProviderId {
        ProviderId::Tailscale
    }

    fn name(&self) -> &'static str {
        "Tailscale"
    }

    fn program(&self) -> &'static str {
        PROGRAM
    }

    fn install_url(&self) -> &'static str {
        "https://tailscale.com/download"
    }

    fn url_stream(&self) -> Stream {
        Stream::Stdout
    }

    fn parse_url(&self, line: &str) -> Option<String> {
        let rest = line.trim().strip_prefix("https://")?.strip_suffix('/')?;
        let (host, port) = rest.split_once(':').map_or((rest, None), |(h, p)| (h, Some(p)));
        let labels: Vec<&str> = host.split('.').collect();
        let [machine @ .., "ts", "net"] = labels.as_slice() else { return None };
        let label =
            |l: &&str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        let port = port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
        (machine.len() >= 2 && machine.iter().all(label) && port).then(|| format!("https://{rest}"))
    }

    fn visibilities(&self) -> &'static [Visibility] {
        &[Visibility::Tailnet, Visibility::Public]
    }

    fn summary(&self) -> &'static str {
        "Uses your tailnet; Funnel makes it public."
    }

    fn note(&self) -> &'static str {
        TAILSCALE_NOTE
    }

    fn visibility_note(&self, v: Visibility) -> &'static str {
        match v {
            Visibility::Public => PUBLIC_LINK_NOTE,
            Visibility::Tailnet | Visibility::Private | Visibility::Tenant => TAILNET_LINK_NOTE,
        }
    }

    fn keeps_url(&self) -> bool {
        true
    }

    fn output_failure(&self, line: &str, v: Visibility) -> Option<String> {
        output_failure(line, v)
    }
}

/// A foreground `tailscale serve|funnel` on one HTTPS port: no setup step.
pub struct Serve {
    command: Command,
    port: u16,
}

impl Serve {
    pub fn new(target: &Target, v: Visibility, port: u16) -> Self {
        Self { command: command(target, v, port), port }
    }
}

impl Launch for Serve {
    fn next(&mut self, _setup_stdout: Option<&str>) -> Result<Step, String> {
        Ok(Step::Host(self.command.clone()))
    }

    fn https_port(&self) -> Option<u16> {
        Some(self.port)
    }
}

/// The HTTPS ports a tunnel of visibility `v` may use, in the order they are handed out.
fn allowed(v: Visibility) -> Vec<u16> {
    match v {
        Visibility::Public => FUNNEL_PORTS.to_vec(),
        Visibility::Tailnet | Visibility::Private | Visibility::Tenant => {
            FUNNEL_PORTS.into_iter().chain(8444..=8499).collect()
        }
    }
}

/// Whether a tunnel of visibility `v` may use HTTPS port `port`.
pub fn allows(v: Visibility, port: u16) -> bool {
    allowed(v).contains(&port)
}

/// The HTTPS port for a new tunnel: `kept` when allowed and free, else the first free one not in
/// `avoid`, else the first free one. `used` are the ports it can't have (the running Tailscale
/// tunnels', and the one its last run found taken); `avoid` are ports another config held this
/// session or another kept tunnel keeps.
pub fn assign_port(v: Visibility, used: &[u16], avoid: &[u16], kept: Option<u16>) -> Result<u16, String> {
    let ports = allowed(v);
    let free = |p: &u16| !used.contains(p);
    kept.filter(|p| ports.contains(p) && free(p))
        .or_else(|| ports.iter().copied().find(|p| free(p) && !avoid.contains(p)))
        .or_else(|| ports.into_iter().find(free))
        .ok_or_else(|| messages::no_free_port(v))
}

/// `tailscale serve|funnel --https=<port> <destination>`; stays in the foreground until stopped.
pub fn command(target: &Target, v: Visibility, port: u16) -> Command {
    let verb = if v == Visibility::Public { "funnel" } else { "serve" };
    let destination = match target.scheme {
        Scheme::Https if target.is_local() => format!("https+insecure://{}", target.label()),
        _ => target.origin(),
    };
    Command::new(PROGRAM).args([verb.to_string(), format!("--https={port}"), destination])
}

/// The host of a bare `https://` link line, when it is not a tailnet address.
fn bare_link(line: &str) -> Option<&str> {
    let line = line.trim();
    let rest = line.strip_prefix("https://")?;
    let host = rest.split(['/', ':', '?']).next()?;
    let tailnet = host == "ts.net" || host.ends_with(".ts.net");
    (!line.contains(char::is_whitespace) && !host.is_empty() && !tailnet).then_some(line)
}

/// The `https://tailscale.com/s/...` link a "not enabled" line points at.
fn doc_link(line: &str) -> Option<&str> {
    let start = line.find("https://")?;
    let link = line[start..].split_whitespace().next()?;
    Some(link.trim_end_matches(['.', ',', ')', '"']))
}

/// The link to the admin console page that enables Funnel or HTTPS, if `line` carries one.
fn link_in(line: &str) -> Option<&str> {
    match NEEDS_ENABLING.iter().any(|m| line.contains(m)) {
        true => doc_link(line),
        false => bare_link(line),
    }
}

/// The first output line that fails a starting tunnel: what it failed on.
pub fn first_failure(lines: &[String]) -> Option<&str> {
    lines.iter().map(String::as_str).find(|line| output_failure(line, Visibility::Tailnet).is_some())
}

/// The admin console link in the output of a tunnel that failed because Funnel or HTTPS needs
/// enabling.
pub fn enable_link(lines: &[String]) -> Option<String> {
    first_failure(lines).and_then(link_in).map(str::to_string)
}

/// The port named by a "listener already exists" line.
pub fn busy_port(line: &str) -> Option<u16> {
    let rest = &line[line.find(BUSY)? + BUSY.len()..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    rest[..digits].parse().ok()
}

/// Why an output line (any stream) means the tunnel can't start, in words for the user.
fn output_failure(line: &str, v: Visibility) -> Option<String> {
    if let Some(link) = link_in(line) {
        return Some(match v {
            Visibility::Public => messages::enable_funnel(link),
            Visibility::Tailnet | Visibility::Private | Visibility::Tenant => messages::enable_https(link),
        });
    }
    if NOT_RUNNING.iter().any(|m| line.contains(m)) {
        return Some(messages::TAILSCALE_NOT_RUNNING.into());
    }
    busy_port(line).map(messages::port_in_use)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::parse;

    // Fixtures are reconstructed from the tailscale/tailscale source (cmd/tailscale/cli/serve_v2.go,
    // serve_legacy.go, ipn/serve.go), not recorded: no real CLI was run. The admin console link
    // text comes from the control server and is a guess.
    const SERVE: &str = include_str!("../tests/fixtures/tailscale-serve.stdout");
    const FUNNEL: &str = include_str!("../tests/fixtures/tailscale-funnel.stdout");
    const NOT_ENABLED: &str = include_str!("../tests/fixtures/tailscale-funnel-not-enabled.stdout");
    const NOT_RUNNING_ERR: &str = include_str!("../tests/fixtures/tailscale-not-running.stderr");
    const IN_USE: &str = include_str!("../tests/fixtures/tailscale-port-in-use.stderr");

    fn url(line: &str) -> Option<String> {
        Tailscale.parse_url(line)
    }

    fn first_url(output: &str) -> Option<String> {
        output.lines().find_map(url)
    }

    fn cmd(target: &str, v: Visibility, port: u16) -> Vec<String> {
        let c = command(&parse(target).unwrap(), v, port);
        std::iter::once(c.program.clone()).chain(c.args.clone()).collect()
    }

    #[test]
    fn url_from_serve_without_port() {
        assert_eq!(first_url(SERVE).as_deref(), Some("https://box.tail1234.ts.net"));
    }

    #[test]
    fn url_from_funnel_with_port() {
        assert_eq!(first_url(FUNNEL).as_deref(), Some("https://box.tail1234.ts.net:8443"));
    }

    #[test]
    fn url_ignores_other_lines() {
        for line in ["Available on the internet:", "|-- proxy http://localhost:5173", "Press Ctrl+C to exit.", ""] {
            assert_eq!(url(line), None, "{line:?}");
        }
        assert_eq!(first_url(NOT_ENABLED), None);
    }

    #[test]
    fn url_tolerates_surrounding_whitespace() {
        assert_eq!(url("  https://a.b.ts.net/\r").as_deref(), Some("https://a.b.ts.net"));
        assert_eq!(
            url("https://my-box.tail-net.ts.net:10000/").as_deref(),
            Some("https://my-box.tail-net.ts.net:10000")
        );
    }

    #[test]
    fn url_refuses_look_alikes() {
        for bad in [
            "https://box.tail1234.ts.net.evil.com/",
            "http://box.tail1234.ts.net/",
            "https://BOX.tail1234.ts.net/",
            "https://ts.net/",
            "https://tail1234.ts.net/",
            "https://.tail1234.ts.net/",
            "https://box..ts.net/",
            "https://box.tail1234.ts.net",
            "https://box.tail1234.ts.net:/",
            "https://box.tail1234.ts.net:84a3/",
            "https://box.tail1234.ts.net/path",
            "see https://box.tail1234.ts.net/",
            "https://x@box.tail1234.ts.net/",
        ] {
            assert_eq!(url(bad), None, "{bad}");
        }
    }

    #[test]
    fn provider_facts() {
        let p = Tailscale;
        assert_eq!((p.id(), p.name(), p.program()), (ProviderId::Tailscale, "Tailscale", "tailscale"));
        assert_eq!(p.install_url(), "https://tailscale.com/download");
        assert_eq!(p.url_stream(), Stream::Stdout);
        assert_eq!(p.visibilities(), [Visibility::Tailnet, Visibility::Public]);
        assert_eq!(p.note(), "Tailnet or public (Funnel) link; needs Tailscale running");
        assert_eq!(p.visibility_note(Visibility::Tailnet), "Only people and devices in your tailnet can open it.");
        assert_eq!(p.visibility_note(Visibility::Public), "Anyone with this link can open it.");
        assert!(!p.local_only());
        assert!(p.keeps_url());
    }

    #[test]
    fn ports_share_one_pool_in_order() {
        assert_eq!(assign_port(Visibility::Tailnet, &[], &[], None), Ok(443));
        assert_eq!(assign_port(Visibility::Tailnet, &[443], &[], None), Ok(8443));
        assert_eq!(assign_port(Visibility::Tailnet, &[443, 8443], &[], None), Ok(10000));
        assert_eq!(assign_port(Visibility::Tailnet, &[443, 8443, 10000], &[], None), Ok(8444));
        assert_eq!(assign_port(Visibility::Public, &[8443], &[], None), Ok(443));
        assert_eq!(assign_port(Visibility::Public, &[443, 10000], &[], None), Ok(8443));
    }

    #[test]
    fn funnel_allows_three_ports() {
        let err = assign_port(Visibility::Public, &[443, 8443, 10000], &[], None).unwrap_err();
        assert_eq!(
            err,
            "All HTTPS ports Tailscale Funnel allows (443, 8443, 10000) are in use. Stop a Tailscale tunnel first."
        );
        // A tailnet tunnel on a Funnel port does not free it.
        assert!(assign_port(Visibility::Public, &[443, 8443, 10000, 8444], &[], None).is_err());
    }

    #[test]
    fn tailnet_allows_fifty_nine_ports() {
        let mut used = Vec::new();
        for _ in 0..59 {
            used.push(assign_port(Visibility::Tailnet, &used, &[], None).unwrap());
        }
        assert_eq!(used.len(), 59);
        assert_eq!(used.last(), Some(&8499));
        assert_eq!(
            assign_port(Visibility::Tailnet, &used, &[], None).unwrap_err(),
            "All HTTPS ports for Tailscale tunnels are in use. Stop a Tailscale tunnel first."
        );
    }

    #[test]
    fn kept_port_is_reused_when_allowed_and_free() {
        assert_eq!(assign_port(Visibility::Tailnet, &[443], &[], Some(8450)), Ok(8450));
        assert_eq!(assign_port(Visibility::Public, &[], &[], Some(10000)), Ok(10000));
    }

    #[test]
    fn kept_port_busy_or_not_allowed_falls_back() {
        assert_eq!(assign_port(Visibility::Tailnet, &[443, 8450], &[], Some(8450)), Ok(8443));
        assert_eq!(assign_port(Visibility::Public, &[], &[], Some(8444)), Ok(443));
        assert_eq!(assign_port(Visibility::Tailnet, &[], &[], Some(9000)), Ok(443));
    }

    #[test]
    fn tailnet_command() {
        assert_eq!(
            cmd("5173", Visibility::Tailnet, 443),
            ["tailscale", "serve", "--https=443", "http://localhost:5173"]
        );
    }

    #[test]
    fn funnel_command() {
        assert_eq!(
            cmd("127.0.0.1:3000", Visibility::Public, 8443),
            ["tailscale", "funnel", "--https=8443", "http://127.0.0.1:3000"]
        );
    }

    #[test]
    fn https_targets() {
        assert_eq!(cmd("https://localhost:8443", Visibility::Tailnet, 443)[3], "https+insecure://localhost:8443");
        assert_eq!(cmd("https://localhost:5173", Visibility::Public, 443)[3], "https+insecure://localhost:5173");
        assert_eq!(cmd("https://[::1]:9000", Visibility::Tailnet, 443)[3], "https+insecure://[::1]:9000");
        assert_eq!(cmd("https://example.com", Visibility::Tailnet, 443)[3], "https://example.com:443");
    }

    #[test]
    fn remote_http_target() {
        assert_eq!(cmd("192.168.1.5:3000", Visibility::Public, 443)[3], "http://192.168.1.5:3000");
    }

    #[test]
    fn enable_link_from_bare_url() {
        let lines: Vec<String> = NOT_ENABLED.lines().map(String::from).collect();
        let link = "https://login.tailscale.com/f/funnel?node=nABC123CNTRL";
        assert_eq!(enable_link(&lines).as_deref(), Some(link));
        let bare = format!("         {link}");
        assert_eq!(
            output_failure(&bare, Visibility::Public),
            Some(format!("Enable Funnel in the Tailscale admin console, then retry: {link}"))
        );
        assert_eq!(
            output_failure(&bare, Visibility::Tailnet),
            Some(format!("Enable HTTPS in the Tailscale admin console, then retry: {link}"))
        );
        assert_eq!(output_failure("Funnel is not enabled on your tailnet.", Visibility::Public), None);
    }

    #[test]
    fn enable_link_from_attribute_errors() {
        let funnel = "Funnel not available; \"funnel\" node attribute not set. See https://tailscale.com/s/no-funnel.";
        let https = "Funnel not available; HTTPS must be enabled. See https://tailscale.com/s/https.";
        assert_eq!(
            output_failure(funnel, Visibility::Public).as_deref(),
            Some("Enable Funnel in the Tailscale admin console, then retry: https://tailscale.com/s/no-funnel")
        );
        assert_eq!(
            output_failure(https, Visibility::Tailnet).as_deref(),
            Some("Enable HTTPS in the Tailscale admin console, then retry: https://tailscale.com/s/https")
        );
        assert_eq!(enable_link(&[String::new(), funnel.into()]).as_deref(), Some("https://tailscale.com/s/no-funnel"));
    }

    #[test]
    fn ports_to_avoid_are_given_last() {
        assert_eq!(assign_port(Visibility::Public, &[], &[443], None), Ok(8443));
        assert_eq!(assign_port(Visibility::Public, &[8443], &[443, 10000], None), Ok(443));
        assert_eq!(assign_port(Visibility::Tailnet, &[443], &[8443, 10000], None), Ok(8444));
        // A kept port is used even when avoided; a used one never.
        assert_eq!(assign_port(Visibility::Public, &[], &[443], Some(443)), Ok(443));
        assert!(assign_port(Visibility::Public, &[443, 8443, 10000], &[], Some(443)).is_err());
    }

    #[test]
    fn allowed_ports() {
        assert!(allows(Visibility::Public, 10000) && allows(Visibility::Tailnet, 8499));
        assert!(!allows(Visibility::Public, 8444) && !allows(Visibility::Tailnet, 80));
    }

    #[test]
    fn only_the_first_failure_gives_an_enable_link() {
        let link = "https://login.tailscale.com/f/funnel?node=n1";
        let lines = |first: &str| vec!["Available on the internet:".to_string(), first.into(), link.into()];
        assert_eq!(first_failure(&lines("Tailscale is stopped.")), Some("Tailscale is stopped."));
        assert_eq!(enable_link(&lines("Tailscale is stopped.")), None);
        assert_eq!(first_failure(&lines("")), Some(link));
        assert_eq!(enable_link(&lines("")).as_deref(), Some(link));
        assert_eq!(first_failure(&["https://box.tail1234.ts.net/".into()]), None);
    }

    #[test]
    fn tailnet_urls_are_not_enable_links() {
        for line in ["https://box.tail1234.ts.net/", "https://ts.net/", "Available on the internet:", ""] {
            assert_eq!(output_failure(line, Visibility::Public), None, "{line:?}");
        }
        assert_eq!(enable_link(&["https://box.tail1234.ts.net:8443/".into()]), None);
        assert_eq!(enable_link(&[]), None);
        // Text with a link inside is not a bare link line.
        assert_eq!(output_failure("Go to https://login.tailscale.com now", Visibility::Public), None);
    }

    #[test]
    fn not_running() {
        let want = "Tailscale is not running or not signed in. Start Tailscale, sign in, then retry.";
        assert_eq!(output_failure(NOT_RUNNING_ERR, Visibility::Tailnet).as_deref(), Some(want));
        for line in [
            "getting client status: failed to connect to local Tailscale service; is Tailscale running?",
            "Tailscale is stopped.",
            "Logged out.",
            "Machine is not yet approved by tailnet admin.",
        ] {
            assert_eq!(output_failure(line, Visibility::Public).as_deref(), Some(want), "{line}");
        }
    }

    #[test]
    fn port_in_use() {
        assert_eq!(busy_port(IN_USE), Some(8443));
        assert_eq!(busy_port("foreground listener already exists for port 443"), Some(443));
        assert_eq!(busy_port("listener already exists for port x"), None);
        assert_eq!(busy_port("listener already exists for port 99999"), None);
        assert_eq!(busy_port("all good"), None);
        assert_eq!(
            output_failure(IN_USE, Visibility::Tailnet).as_deref(),
            Some(
                "HTTPS port 8443 is already served by another Tailscale config. Turn it off with `tailscale serve --https=8443 off`, or Retry to use another port."
            )
        );
    }

    #[test]
    fn healthy_output_is_no_failure() {
        for line in SERVE.lines().chain(FUNNEL.lines()) {
            assert_eq!(output_failure(line, Visibility::Public), None, "{line:?}");
        }
    }
}
