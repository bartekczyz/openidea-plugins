//! Maps host errors to a user message and the fixes worth offering.

use crate::devtunnel::{is_auth_error, is_gone};
use crate::messages;
use crate::provider::ProviderId;
use crate::tailscale;
use crate::tunnel::Tunnel;
use openidea_plugin::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    OpenPermissions,
    /// The install page of the provider's CLI.
    Install,
    /// Sign in to Dev Tunnels, then retry the tunnel.
    SignIn,
    /// Open the Tailscale admin console page that enables Funnel or HTTPS.
    EnableFeature,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub fixes: Vec<Fix>,
}

impl Failure {
    pub fn new(message: String, fixes: &[Fix]) -> Self {
        Self { message, fixes: fixes.to_vec() }
    }
}

pub fn classify(error: &Error, program: &str) -> Failure {
    match error {
        Error::Denied(m) if m.contains("not trusted") => Failure::new(messages::untrusted(program), &[]),
        Error::Denied(_) => Failure::new(messages::not_allowed(program), &[Fix::OpenPermissions]),
        Error::Failed(m) if m.contains("was not found on PATH when this permission was allowed") => {
            let message = match program == crate::tailscale::PROGRAM {
                true => format!("{} {}", messages::not_found(program), messages::TAILSCALE_APP_CLI),
                false => messages::not_found(program),
            };
            Failure::new(message, &[Fix::Install, Fix::OpenPermissions])
        }
        // The host's text, or the supervisor's own refusal.
        Error::Invalid(m)
            if m.contains("too many processes")
                || m.contains("processes may run at once")
                || m == messages::TOO_MANY =>
        {
            Failure::new(messages::TOO_MANY.into(), &[])
        }
        // The plugin's own refusals (and the host's) read best without the kind.
        Error::Invalid(m) => Failure::new(m.clone(), &[]),
        other => Failure::new(other.to_string(), &[]),
    }
}

/// The text of an error, without the kind the host prefixes.
pub fn text(error: &Error) -> String {
    match error {
        Error::NotFound(m) | Error::Invalid(m) | Error::Failed(m) => m.clone(),
        other => other.to_string(),
    }
}

fn devtunnel_says(tunnel: &Tunnel, says: fn(&str) -> bool) -> bool {
    tunnel.provider == ProviderId::DevTunnels && tunnel.run_output().iter().any(|line| says(line))
}

/// A kept Dev Tunnels tunnel that failed because the tunnel no longer exists.
pub fn tunnel_gone(tunnel: &Tunnel) -> bool {
    tunnel.keep_url && devtunnel_says(tunnel, is_gone)
}

/// The admin console link a failed Tailscale tunnel printed to enable Funnel or HTTPS.
pub fn admin_link(tunnel: &Tunnel) -> Option<String> {
    (tunnel.provider == ProviderId::Tailscale).then(|| tailscale::enable_link(tunnel.run_output())).flatten()
}

/// The HTTPS ports a failed Tailscale tunnel found held by another serve config.
pub fn busy_ports(tunnel: &Tunnel) -> Vec<u16> {
    match tunnel.provider == ProviderId::Tailscale {
        true => tunnel.run_output().iter().filter_map(|line| tailscale::busy_port(line)).collect(),
        false => Vec::new(),
    }
}

/// Why a tunnel failed, and what may fix it: signing in when Dev Tunnels refused the sign-in,
/// enabling a Tailscale feature when Tailscale printed where.
pub fn of_tunnel(tunnel: &Tunnel) -> Failure {
    let message = match tunnel_gone(tunnel) {
        true => messages::TUNNEL_GONE.into(),
        false => tunnel.error.clone().unwrap_or_default(),
    };
    let mut fixes = tunnel.fixes.clone();
    if devtunnel_says(tunnel, is_auth_error) {
        fixes.insert(0, Fix::SignIn);
    }
    if admin_link(tunnel).is_some() {
        fixes.insert(0, Fix::EnableFeature);
    }
    Failure { message, fixes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::parse;
    use crate::tunnel::{Status, Visibility};

    const PROGRAM: &str = "cloudflared";

    #[test]
    fn untrusted_project() {
        let e = Error::Denied("project is not trusted for process execution".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: messages::untrusted(PROGRAM), fixes: vec![] });
    }

    #[test]
    fn capability_refused() {
        let e = Error::Denied("process:cloudflared".into());
        let f = classify(&e, PROGRAM);
        assert_eq!(f.message, messages::not_allowed(PROGRAM));
        assert_eq!(f.fixes, [Fix::OpenPermissions]);
    }

    #[test]
    fn cli_missing() {
        let e = Error::Failed(
            "process:cloudflared: `cloudflared` was not found on PATH when this permission was allowed. Restarting doesn't approve it".into(),
        );
        let f = classify(&e, PROGRAM);
        assert_eq!(f.message, messages::not_found(PROGRAM));
        assert_eq!(f.fixes, [Fix::Install, Fix::OpenPermissions]);
    }

    #[test]
    fn tailscale_missing_mentions_the_app_cli() {
        let e = Error::Failed(
            "process:tailscale: `tailscale` was not found on PATH when this permission was allowed.".into(),
        );
        let f = classify(&e, "tailscale");
        assert_eq!(f.message, format!("{} {}", messages::not_found("tailscale"), messages::TAILSCALE_APP_CLI));
        assert_eq!(f.fixes, [Fix::Install, Fix::OpenPermissions]);
    }

    #[test]
    fn too_many_from_host() {
        let e = Error::Invalid("too many processes (8)".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: messages::TOO_MANY.into(), fixes: vec![] });
    }

    #[test]
    fn too_many_from_the_real_host() {
        let e = Error::Invalid("at most 8 processes may run at once: release one first".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: messages::TOO_MANY.into(), fixes: vec![] });
    }

    #[test]
    fn too_many_from_supervisor() {
        let e = Error::Invalid(messages::TOO_MANY.into());
        assert_eq!(classify(&e, PROGRAM).message, messages::TOO_MANY);
    }

    #[test]
    fn other_errors_use_their_text() {
        let e = Error::Failed("boom".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: "boom".into(), fixes: vec![] });
        let e = Error::Invalid("bad".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: "bad".into(), fixes: vec![] });
    }

    fn failed(provider: ProviderId, keep_url: bool, output: &[&str]) -> Tunnel {
        Tunnel {
            id: "t1".into(),
            name: "localhost:3000".into(),
            project: "/p".into(),
            target: parse("3000").unwrap(),
            provider,
            status: Status::Failed,
            url: None,
            error: Some("devtunnel exited with code 1".into()),
            fixes: Vec::new(),
            output: output.iter().map(|l| l.to_string()).collect(),
            run_lines: output.len(),
            output_seq: 0,
            auto_start: false,
            from_window: true,
            visibility: Visibility::Private,
            keep_url,
            devtunnel_id: Some("abc.euw".into()),
            https_port: None,
        }
    }

    #[test]
    fn text_drops_the_kind() {
        assert_eq!(text(&Error::NotFound(messages::NO_TUNNEL.into())), messages::NO_TUNNEL);
        assert_eq!(text(&Error::Invalid("bad".into())), "bad");
        assert_eq!(text(&Error::Failed("boom".into())), "boom");
        assert_eq!(text(&Error::Cancelled), "cancelled");
    }

    #[test]
    fn tunnel_failure_uses_its_error_and_fixes() {
        let mut t = failed(ProviderId::DevTunnels, false, &["boom"]);
        t.fixes = vec![Fix::OpenPermissions];
        assert_eq!(
            of_tunnel(&t),
            Failure { message: "devtunnel exited with code 1".into(), fixes: vec![Fix::OpenPermissions] }
        );
    }

    #[test]
    fn auth_errors_offer_sign_in_first() {
        let mut t = failed(ProviderId::DevTunnels, false, &["Error: Login token expired."]);
        t.fixes = vec![Fix::Install];
        assert_eq!(of_tunnel(&t).fixes, [Fix::SignIn, Fix::Install]);
        // Only Dev Tunnels has a sign-in to offer.
        let t = failed(ProviderId::Cloudflare, false, &["Unauthorized"]);
        assert!(of_tunnel(&t).fixes.is_empty());
    }

    // Reconstructed from the tailscale source, not recorded.
    const ENABLE_LINK: &str = "https://login.tailscale.com/f/funnel?node=nABC123CNTRL";

    #[test]
    fn tailscale_enable_links_offer_the_admin_console() {
        let t = failed(ProviderId::Tailscale, false, &["", &format!("         {ENABLE_LINK}")]);
        assert_eq!(admin_link(&t).as_deref(), Some(ENABLE_LINK));
        assert_eq!(of_tunnel(&t).fixes, [Fix::EnableFeature]);
        let doc = "Funnel not available; \"funnel\" node attribute not set. See https://tailscale.com/s/no-funnel.";
        let t = failed(ProviderId::Tailscale, false, &[doc]);
        assert_eq!(admin_link(&t).as_deref(), Some("https://tailscale.com/s/no-funnel"));
    }

    #[test]
    fn busy_ports_come_from_a_tailscale_run() {
        let busy = "sending serve config: updating config: listener already exists for port 8443";
        assert_eq!(busy_ports(&failed(ProviderId::Tailscale, false, &["x", busy])), [8443]);
        assert!(busy_ports(&failed(ProviderId::Cloudflare, false, &[busy])).is_empty());
        let mut t = failed(ProviderId::Tailscale, false, &[busy]);
        t.run_lines = 0;
        assert!(busy_ports(&t).is_empty());
    }

    #[test]
    fn no_admin_console_without_a_link() {
        // Not running: only Retry.
        let t = failed(ProviderId::Tailscale, false, &["Tailscale is stopped."]);
        assert_eq!((admin_link(&t), of_tunnel(&t).fixes), (None, vec![]));
        // Another provider's link lines are not Tailscale's.
        let t = failed(ProviderId::Cloudflare, false, &[ENABLE_LINK]);
        assert_eq!((admin_link(&t), of_tunnel(&t).fixes), (None, vec![]));
        // An earlier run's link does not count.
        let mut t = failed(ProviderId::Tailscale, false, &[ENABLE_LINK]);
        t.run_lines = 0;
        assert_eq!(admin_link(&t), None);
    }

    #[test]
    fn only_the_current_run_counts() {
        let mut t = failed(ProviderId::DevTunnels, true, &["Tunnel not found.", "Unauthorized"]);
        t.run_lines = 0;
        assert!(!tunnel_gone(&t));
        assert!(of_tunnel(&t).fixes.is_empty());
    }

    #[test]
    fn a_kept_tunnel_that_expired_is_gone() {
        let t = failed(ProviderId::DevTunnels, true, &["Tunnel not found."]);
        assert!(tunnel_gone(&t));
        assert_eq!(of_tunnel(&t).message, messages::TUNNEL_GONE);
        // A tunnel not kept was created just now, and a Cloudflare one has no tunnel to lose.
        assert!(!tunnel_gone(&failed(ProviderId::DevTunnels, false, &["Tunnel not found."])));
        assert!(!tunnel_gone(&failed(ProviderId::Cloudflare, true, &["tunnel not found"])));
        assert!(!tunnel_gone(&failed(ProviderId::DevTunnels, true, &["boom"])));
    }
}
