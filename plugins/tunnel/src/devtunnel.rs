//! Microsoft Dev Tunnels through the `devtunnel` CLI: command lines and output parsing.

use crate::messages::{DEVTUNNEL_PUBLIC_NOTE, DEVTUNNELS_NOTE, NO_TUNNEL_ID, PRIVATE_LINK_NOTE, TENANT_LINK_NOTE};
use crate::provider::{Launch, Provider, ProviderId, Step, Stream};
use crate::target::Target;
use crate::tunnel::Visibility;
use openidea_plugin::host::Command;
use serde::Deserialize;
use std::collections::VecDeque;

pub struct DevTunnels;

pub const PROGRAM: &str = "devtunnel";
const HOST_SUFFIX: [&str; 2] = ["devtunnels", "ms"];
const AUTH_ERRORS: [&str; 4] = ["login token expired", "not logged in", "unauthorized", "not authorized"];
const GONE_ERRORS: [&str; 2] = ["tunnel not found", "tunnel is expired"];

impl Provider for DevTunnels {
    fn id(&self) -> ProviderId {
        ProviderId::DevTunnels
    }

    fn name(&self) -> &'static str {
        "Dev Tunnels"
    }

    fn program(&self) -> &'static str {
        PROGRAM
    }

    fn install_url(&self) -> &'static str {
        "https://learn.microsoft.com/azure/developer/dev-tunnels/get-started"
    }

    fn url_stream(&self) -> Stream {
        Stream::Stdout
    }

    fn parse_url(&self, line: &str) -> Option<String> {
        let line = strip_ansi(line);
        line.match_indices("https://").find_map(|(i, m)| tunnel_url(&line[i + m.len()..]))
    }

    fn visibilities(&self) -> &'static [Visibility] {
        &[Visibility::Private, Visibility::Tenant, Visibility::Public]
    }

    fn note(&self) -> &'static str {
        DEVTUNNELS_NOTE
    }

    fn visibility_note(&self, v: Visibility) -> &'static str {
        match v {
            Visibility::Private => PRIVATE_LINK_NOTE,
            Visibility::Tenant => TENANT_LINK_NOTE,
            Visibility::Public => DEVTUNNEL_PUBLIC_NOTE,
        }
    }

    fn local_only(&self) -> bool {
        true
    }
}

/// `s` without ANSI CSI sequences (`ESC [ params final`).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for f in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&f) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `<label>-<port>.<cluster>.devtunnels.ms` at the start of `s`, as an https URL.
/// Skips the `:port` form and the `-inspect` URL.
fn tunnel_url(s: &str) -> Option<String> {
    let len =
        s.bytes().take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.')).count();
    let (host, rest) = s.split_at(len);
    let continues = rest.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':'));
    let parts: Vec<&str> = host.split('.').collect();
    let [first, cluster, suffix @ ..] = parts.as_slice() else { return None };
    let (label, port) = first.split_once('-')?;
    let alnum = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let valid = alnum(label) && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && alnum(cluster);
    (valid && suffix == HOST_SUFFIX && !continues).then(|| format!("https://{host}"))
}

fn devtunnel(args: &[&str]) -> Command {
    Command::new(PROGRAM).args(args.iter().copied().chain(["--nologo"]))
}

/// `devtunnel user show --json`.
pub fn user_show() -> Command {
    devtunnel(&["user", "show", "--json"])
}

/// `devtunnel user login`, with GitHub when `github` is set.
pub fn login(github: bool) -> Command {
    match github {
        true => devtunnel(&["user", "login", "-g"]),
        false => devtunnel(&["user", "login"]),
    }
}

/// `devtunnel create`, open to anonymous visitors when `public` is set.
pub fn create(public: bool) -> Command {
    match public {
        true => devtunnel(&["create", "--json", "--allow-anonymous"]),
        false => devtunnel(&["create", "--json"]),
    }
}

pub fn port_create(id: &str, target: &Target) -> Command {
    let port = target.port.to_string();
    devtunnel(&["port", "create", id, "-p", &port, "--protocol", target.scheme.as_str()])
}

pub fn access_tenant(id: &str) -> Command {
    devtunnel(&["access", "create", id, "--tenant"])
}

pub fn access_public(id: &str) -> Command {
    devtunnel(&["access", "create", id, "--anonymous"])
}

pub fn access_reset(id: &str) -> Command {
    devtunnel(&["access", "reset", id])
}

pub fn host(id: &str) -> Command {
    devtunnel(&["host", id])
}

pub fn delete(id: &str) -> Command {
    devtunnel(&["delete", id, "--force"])
}

/// The access a new tunnel has once `create` ran, when it is known: tenant access is a later
/// step that may not run.
pub fn created_visibility(v: Visibility) -> Option<Visibility> {
    (v != Visibility::Tenant).then_some(v)
}

/// A Dev Tunnels tunnel made earlier, to host again.
pub struct Existing {
    pub id: String,
    /// Its access, `None` when unknown.
    pub visibility: Option<Visibility>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Create,
    Port,
    Reset,
    Tenant,
    Public,
}

/// Creates (or adjusts) a tunnel, then hosts it.
pub struct Setup {
    target: Target,
    public: bool,
    id: Option<String>,
    todo: VecDeque<Stage>,
    /// The last step was `create`: its stdout holds the id.
    creating: bool,
}

impl Setup {
    /// A new public tunnel is created open to anonymous visitors, so it needs no access step.
    /// An existing tunnel whose access is not known to be `visibility` has it reset and set.
    pub fn new(target: Target, visibility: Visibility, existing: Option<Existing>) -> Self {
        use Stage::*;
        let (id, todo) = match existing {
            None if visibility == Visibility::Tenant => (None, vec![Create, Port, Tenant]),
            None => (None, vec![Create, Port]),
            Some(e) if e.visibility == Some(visibility) => (Some(e.id), vec![]),
            Some(e) => match visibility {
                Visibility::Private => (Some(e.id), vec![Reset]),
                Visibility::Tenant => (Some(e.id), vec![Reset, Tenant]),
                Visibility::Public => (Some(e.id), vec![Reset, Public]),
            },
        };
        Self { target, public: visibility == Visibility::Public, id, todo: todo.into(), creating: false }
    }

    fn id(&self) -> Result<&str, String> {
        self.id.as_deref().ok_or_else(|| NO_TUNNEL_ID.to_string())
    }
}

impl Launch for Setup {
    fn next(&mut self, setup_stdout: Option<&str>) -> Result<Step, String> {
        if std::mem::take(&mut self.creating) {
            self.id = setup_stdout.and_then(created_id);
        }
        Ok(match self.todo.pop_front() {
            Some(Stage::Create) => {
                self.creating = true;
                Step::Setup(create(self.public))
            }
            Some(Stage::Port) => Step::Setup(port_create(self.id()?, &self.target)),
            Some(Stage::Reset) => Step::Setup(access_reset(self.id()?)),
            Some(Stage::Tenant) => Step::Setup(access_tenant(self.id()?)),
            Some(Stage::Public) => Step::Setup(access_public(self.id()?)),
            None => Step::Host(host(self.id()?)),
        })
    }

    fn remote_id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

/// The first JSON value of `output`, which may start with a banner and end with other text.
fn json_value<'a, T: Deserialize<'a>>(output: &'a str) -> Option<T> {
    let json = &output[output.find('{')?..];
    serde_json::Deserializer::from_str(json).into_iter::<T>().next()?.ok()
}

/// Whether `devtunnel user show --json` reports a signed-in user.
pub fn is_signed_in(stdout: &str) -> bool {
    #[derive(Deserialize)]
    struct User {
        status: String,
    }
    json_value::<User>(stdout).is_some_and(|u| u.status.eq_ignore_ascii_case("Logged in"))
}

/// The id (with cluster suffix) from `devtunnel create --json`.
pub fn created_id(stdout: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Created {
        tunnel: Tunnel,
    }
    #[derive(Deserialize)]
    struct Tunnel {
        #[serde(rename = "tunnelId")]
        id: String,
    }
    json_value::<Created>(stdout).map(|c| c.tunnel.id).filter(|id| !id.is_empty())
}

fn mentions(line: &str, needles: &[&str]) -> bool {
    let line = line.to_ascii_lowercase();
    needles.iter().any(|n| line.contains(n))
}

/// An output line saying the sign-in is missing or expired.
pub fn is_auth_error(line: &str) -> bool {
    mentions(line, &AUTH_ERRORS)
}

/// An output line saying the tunnel no longer exists.
pub fn is_gone(line: &str) -> bool {
    mentions(line, &GONE_ERRORS)
}

/// Whether `target` is a port on this machine.
pub fn is_local(target: &Target) -> bool {
    ["localhost", "127.0.0.1", "[::1]"].iter().any(|h| target.host.eq_ignore_ascii_case(h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::parse;

    // Fixtures are reconstructed from Microsoft docs and issues (no real CLI was available):
    // host (current format): https://github.com/microsoft/dev-tunnels/issues/578
    // host-legacy: https://learn.microsoft.com/azure/developer/dev-tunnels/get-started
    // create and user show JSON: https://source.dot.net/Aspire.Hosting.DevTunnels/DevTunnelCliClient.cs.html
    const HOST: &str = include_str!("../tests/fixtures/devtunnel-host.stdout");
    const HOST_LEGACY: &str = include_str!("../tests/fixtures/devtunnel-host-legacy.stdout");
    const CREATE: &str = include_str!("../tests/fixtures/devtunnel-create.json");
    const USER: &str = include_str!("../tests/fixtures/devtunnel-user-show.json");
    const USER_SIGNED_OUT: &str = include_str!("../tests/fixtures/devtunnel-user-show-signed-out.json");

    fn url(line: &str) -> Option<String> {
        DevTunnels.parse_url(line)
    }

    fn urls(output: &str) -> Vec<String> {
        output.lines().filter_map(url).collect()
    }

    fn args(c: &Command) -> Vec<&str> {
        assert_eq!(c.program, "devtunnel");
        assert!(c.env.is_empty());
        c.args.iter().map(String::as_str).collect()
    }

    #[test]
    fn metadata() {
        assert_eq!(DevTunnels.url_stream(), Stream::Stdout);
        assert!(DevTunnels.install_url().starts_with("https://learn.microsoft.com/"));
        assert_eq!(
            DevTunnels.visibility_note(Visibility::Private),
            "Only you can open it, after signing in to Dev Tunnels."
        );
        assert_eq!(
            DevTunnels.visibility_note(Visibility::Tenant),
            "People in your Microsoft Entra organization can open it, after signing in."
        );
        assert_eq!(
            DevTunnels.visibility_note(Visibility::Public),
            "Anyone with this link can open it. Visitors see a Dev Tunnels warning page on their first visit."
        );
    }

    #[test]
    fn current_host_output_yields_the_browser_url_only() {
        assert_eq!(urls(HOST), ["https://abcd1234-8000.usw2.devtunnels.ms"]);
    }

    #[test]
    fn legacy_host_output_yields_the_browser_url_only() {
        assert_eq!(urls(HOST_LEGACY), ["https://abcd1234-8080.usw2.devtunnels.ms"]);
    }

    #[test]
    fn legacy_single_url_line() {
        let line = "Hosting port 3000 at https://l3rs99qw-3000.usw2.devtunnels.ms/";
        assert_eq!(url(line).as_deref(), Some("https://l3rs99qw-3000.usw2.devtunnels.ms"));
    }

    #[test]
    fn ignores_ansi_color_codes() {
        let line = "\x1b[1mConnect via browser:\x1b[0m \x1b[36mhttps://abcd1234-8000.usw2.devtunnels.ms\x1b[0m";
        assert_eq!(url(line).as_deref(), Some("https://abcd1234-8000.usw2.devtunnels.ms"));
        let line = "Hosting port: \x1b[32m8000\x1b[0m https://\x1b[36mabcd1234-8000.euw.devtunnels.ms/\x1b[0m";
        assert_eq!(url(line).as_deref(), Some("https://abcd1234-8000.euw.devtunnels.ms"));
    }

    #[test]
    fn skips_port_and_inspect_urls() {
        assert_eq!(url("https://abcd1234.usw2.devtunnels.ms:8000"), None);
        assert_eq!(url("Inspect network activity: https://abcd1234-8000-inspect.usw2.devtunnels.ms"), None);
        assert_eq!(url("https://abcd1234-8000-inspect.usw2.devtunnels.ms/"), None);
    }

    #[test]
    fn refuses_lookalike_hosts() {
        for bad in [
            "https://a-1.euw.devtunnels.ms.evil.com",
            "https://a-1.euw.devtunnels.ms.",
            "https://a-1.euw.devtunnels.msx",
            "https://a-1.euw.devtunnels.ms_x",
            "https://a-1.euw.devtunnels.ms-x",
            "https://tunnel-1.euw.devtunnels.ms:8000",
            "https://a-1.b.euw.devtunnels.ms",
            "https://a-1.devtunnels.ms",
            "https://a-.euw.devtunnels.ms",
            "https://-1.euw.devtunnels.ms",
            "https://a-b.euw.devtunnels.ms",
            "https://a-1.euw.devtunnels.com",
            "https://evil.com/a-1.euw.devtunnels.ms",
            "https://A-1.euw.devtunnels.ms",
            "http://a-1.euw.devtunnels.ms",
            "a-1.euw.devtunnels.ms",
            "",
        ] {
            assert_eq!(url(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn finds_a_later_url_on_the_line() {
        let line = "see https://example.com then https://x1-80.euw.devtunnels.ms,";
        assert_eq!(url(line).as_deref(), Some("https://x1-80.euw.devtunnels.ms"));
    }

    #[test]
    fn strips_ansi() {
        assert_eq!(strip_ansi("\x1b[1;32mok\x1b[0m"), "ok");
        assert_eq!(strip_ansi("plain"), "plain");
        assert_eq!(strip_ansi("a\x1b[K\x1b[2Jb"), "ab");
    }

    #[test]
    fn user_commands() {
        assert_eq!(args(&user_show()), ["user", "show", "--json", "--nologo"]);
        assert_eq!(args(&login(false)), ["user", "login", "--nologo"]);
        assert_eq!(args(&login(true)), ["user", "login", "-g", "--nologo"]);
    }

    #[test]
    fn create_commands() {
        assert_eq!(args(&create(false)), ["create", "--json", "--nologo"]);
        assert_eq!(args(&create(true)), ["create", "--json", "--allow-anonymous", "--nologo"]);
    }

    #[test]
    fn port_create_commands() {
        let http = args(&port_create("abcd1234.euw", &parse("5173").unwrap())).join(" ");
        assert_eq!(http, "port create abcd1234.euw -p 5173 --protocol http --nologo");
        let https = args(&port_create("abcd1234.euw", &parse("https://localhost:8443").unwrap())).join(" ");
        assert_eq!(https, "port create abcd1234.euw -p 8443 --protocol https --nologo");
    }

    #[test]
    fn access_commands() {
        assert_eq!(args(&access_tenant("t.euw")), ["access", "create", "t.euw", "--tenant", "--nologo"]);
        assert_eq!(args(&access_public("t.euw")), ["access", "create", "t.euw", "--anonymous", "--nologo"]);
        assert_eq!(args(&access_reset("t.euw")), ["access", "reset", "t.euw", "--nologo"]);
    }

    #[test]
    fn host_and_delete_commands() {
        assert_eq!(args(&host("t.euw")), ["host", "t.euw", "--nologo"]);
        assert_eq!(args(&delete("t.euw")), ["delete", "t.euw", "--force", "--nologo"]);
    }

    #[test]
    fn host_never_uses_port_flag() {
        for c in [host("t.euw"), create(true), delete("t.euw")] {
            assert!(!c.args.iter().any(|a| a == "-p"), "{:?}", c.args);
        }
    }

    /// Runs `setup` to its host step, giving each setup step `stdout`; the steps' args.
    fn run_setup(mut setup: Setup, stdout: &str) -> Vec<String> {
        let mut steps = Vec::new();
        let mut last = None;
        loop {
            match setup.next(last).unwrap() {
                Step::Setup(c) => steps.push(args(&c).join(" ")),
                Step::Host(c) => {
                    steps.push(format!("HOST {}", args(&c).join(" ")));
                    return steps;
                }
            }
            last = Some(stdout);
        }
    }

    fn existing(id: &str, visibility: Option<Visibility>) -> Option<Existing> {
        Some(Existing { id: id.into(), visibility })
    }

    #[test]
    fn new_private_tunnel_steps() {
        let setup = Setup::new(parse("5173").unwrap(), Visibility::Private, None);
        assert_eq!(setup.remote_id(), None);
        assert_eq!(
            run_setup(setup, CREATE),
            [
                "create --json --nologo",
                "port create abcd1234.euw -p 5173 --protocol http --nologo",
                "HOST host abcd1234.euw --nologo",
            ]
        );
    }

    #[test]
    fn new_tenant_tunnel_steps() {
        let setup = Setup::new(parse("https://localhost:8443").unwrap(), Visibility::Tenant, None);
        assert_eq!(
            run_setup(setup, CREATE),
            [
                "create --json --nologo",
                "port create abcd1234.euw -p 8443 --protocol https --nologo",
                "access create abcd1234.euw --tenant --nologo",
                "HOST host abcd1234.euw --nologo",
            ]
        );
    }

    #[test]
    fn new_public_tunnel_steps() {
        let setup = Setup::new(parse("3000").unwrap(), Visibility::Public, None);
        assert_eq!(
            run_setup(setup, CREATE),
            [
                "create --json --allow-anonymous --nologo",
                "port create abcd1234.euw -p 3000 --protocol http --nologo",
                "HOST host abcd1234.euw --nologo",
            ]
        );
    }

    #[test]
    fn created_id_becomes_the_remote_id() {
        let mut setup = Setup::new(parse("3000").unwrap(), Visibility::Private, None);
        setup.next(None).unwrap();
        assert_eq!(setup.remote_id(), None);
        setup.next(Some(CREATE)).unwrap();
        assert_eq!(setup.remote_id(), Some("abcd1234.euw"));
        // Later stdout does not replace the id.
        setup.next(Some(r#"{"tunnel":{"tunnelId":"other.usw2"}}"#)).unwrap();
        assert_eq!(setup.remote_id(), Some("abcd1234.euw"));
    }

    #[test]
    fn create_without_an_id_fails() {
        let mut setup = Setup::new(parse("3000").unwrap(), Visibility::Private, None);
        setup.next(None).unwrap();
        assert_eq!(setup.next(Some("{}")), Err("devtunnel created no tunnel id.".into()));
        assert_eq!(setup.remote_id(), None);
    }

    #[test]
    fn existing_tunnel_with_same_visibility_only_hosts() {
        for v in [Visibility::Private, Visibility::Tenant, Visibility::Public] {
            let setup = Setup::new(parse("3000").unwrap(), v, existing("x.euw", Some(v)));
            assert_eq!(setup.remote_id(), Some("x.euw"));
            assert_eq!(run_setup(setup, ""), ["HOST host x.euw --nologo"]);
        }
    }

    #[test]
    fn existing_tunnel_with_other_visibility_resets_access() {
        let steps = |v, old| run_setup(Setup::new(parse("3000").unwrap(), v, existing("x.euw", old)), "");
        assert_eq!(
            steps(Visibility::Private, Some(Visibility::Public)),
            ["access reset x.euw --nologo", "HOST host x.euw --nologo"]
        );
        assert_eq!(
            steps(Visibility::Tenant, Some(Visibility::Private)),
            ["access reset x.euw --nologo", "access create x.euw --tenant --nologo", "HOST host x.euw --nologo"]
        );
        assert_eq!(
            steps(Visibility::Public, Some(Visibility::Tenant)),
            ["access reset x.euw --nologo", "access create x.euw --anonymous --nologo", "HOST host x.euw --nologo"]
        );
    }

    #[test]
    fn created_tunnels_know_their_access_unless_a_step_follows() {
        assert_eq!(created_visibility(Visibility::Private), Some(Visibility::Private));
        assert_eq!(created_visibility(Visibility::Public), Some(Visibility::Public));
        assert_eq!(created_visibility(Visibility::Tenant), None);
    }

    #[test]
    fn existing_tunnel_with_unknown_access_resets_it() {
        let steps = |v| run_setup(Setup::new(parse("3000").unwrap(), v, existing("x.euw", None)), "");
        assert_eq!(steps(Visibility::Private), ["access reset x.euw --nologo", "HOST host x.euw --nologo"]);
        assert_eq!(
            steps(Visibility::Tenant),
            ["access reset x.euw --nologo", "access create x.euw --tenant --nologo", "HOST host x.euw --nologo"]
        );
        assert_eq!(
            steps(Visibility::Public),
            ["access reset x.euw --nologo", "access create x.euw --anonymous --nologo", "HOST host x.euw --nologo"]
        );
    }

    #[test]
    fn signed_in_from_fixtures() {
        assert!(is_signed_in(USER));
        assert!(!is_signed_in(USER_SIGNED_OUT));
    }

    #[test]
    fn signed_in_edge_cases() {
        assert!(is_signed_in(r#"{"status":"logged in"}"#));
        assert!(is_signed_in("banner\n{\"status\":\"Logged in\"} trailing"));
        for bad in [
            "",
            "not json",
            "{}",
            r#"{"status":"Logged in "}"#,
            r#"{"status":null}"#,
            r#"{"status":"Logged out"}"#,
            "[1]",
        ] {
            assert!(!is_signed_in(bad), "{bad:?}");
        }
    }

    #[test]
    fn created_id_from_fixture_with_banner() {
        assert_eq!(created_id(CREATE).as_deref(), Some("abcd1234.euw"));
    }

    #[test]
    fn created_id_edge_cases() {
        assert_eq!(created_id(r#"{"tunnel":{"tunnelId":"x.usw2"}}"#).as_deref(), Some("x.usw2"));
        for bad in [
            "",
            "no json",
            "{}",
            r#"{"tunnel":{}}"#,
            r#"{"tunnel":{"tunnelId":""}}"#,
            r#"{"tunnel":{"tunnelId":5}}"#,
            "{",
        ] {
            assert_eq!(created_id(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn auth_errors() {
        for line in
            ["Login token expired.", "ERROR: Not logged in", "Unauthorized", "You are not authorized to do this"]
        {
            assert!(is_auth_error(line), "{line}");
        }
        assert!(!is_auth_error("Hosting port: 8000"));
        assert!(!is_auth_error("Tunnel not found"));
    }

    #[test]
    fn gone_errors() {
        assert!(is_gone("Tunnel not found: abcd.euw"));
        assert!(is_gone("the Tunnel is expired"));
        assert!(!is_gone("Unauthorized"));
        assert!(!is_gone(""));
    }

    #[test]
    fn local_targets() {
        for ok in [
            "5173",
            "localhost:3000",
            "LOCALHOST:3000",
            "http://LocalHost:80",
            "127.0.0.1:80",
            "[::1]:8080",
            "https://localhost:8443",
        ] {
            assert!(is_local(&parse(ok).unwrap()), "{ok}");
        }
        for bad in ["example.com:80", "192.168.1.5:3000", "http://localhost.evil.com", "0.0.0.0:80"] {
            assert!(!is_local(&parse(bad).unwrap()), "{bad}");
        }
    }
}
