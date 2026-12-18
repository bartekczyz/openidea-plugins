//! What a tunnel provider (a CLI that publishes a local port) must tell the plugin.

use crate::messages::PUBLIC_LINK_NOTE;
use crate::tunnel::Visibility;
use openidea_plugin::host::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProviderId {
    Cloudflare,
    DevTunnels,
    Tailscale,
}

impl ProviderId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
            Self::DevTunnels => "devtunnel",
            Self::Tailscale => "tailscale",
        }
    }

    /// Every provider, in the order a window lists them.
    pub fn all() -> &'static [ProviderId] {
        &[Self::Cloudflare, Self::DevTunnels, Self::Tailscale]
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "cloudflare" => Some(Self::Cloudflare),
            "devtunnel" => Some(Self::DevTunnels),
            "tailscale" => Some(Self::Tailscale),
            _ => None,
        }
    }
}

/// The output stream a provider prints its public URL on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

pub trait Provider {
    fn id(&self) -> ProviderId;
    /// What the window calls it.
    fn name(&self) -> &'static str;
    /// Whether it can keep the same URL between restarts (and so between runs of a tunnel).
    fn keeps_url(&self) -> bool {
        false
    }
    /// The CLI, as in the `process:<program>` capability.
    fn program(&self) -> &'static str;
    fn install_url(&self) -> &'static str;
    fn url_stream(&self) -> Stream;
    /// The public URL in one output line, if the line announces it.
    fn parse_url(&self, line: &str) -> Option<String>;
    /// Who may open a link: the visibilities the provider offers.
    fn visibilities(&self) -> &'static [Visibility];
    /// One short sentence on what it costs or needs, for its card in the panel.
    fn summary(&self) -> &'static str;
    /// What the Tunnels window says about it.
    fn note(&self) -> &'static str {
        PUBLIC_LINK_NOTE
    }
    /// What to tell the user about who can open a link of visibility `v`.
    fn visibility_note(&self, _v: Visibility) -> &'static str {
        PUBLIC_LINK_NOTE
    }
    /// Whether it can share only a port on this machine.
    fn local_only(&self) -> bool {
        false
    }
    /// Why an output line (either stream) of a starting tunnel means it can't come up,
    /// in words for the user.
    fn output_failure(&self, _line: &str, _v: Visibility) -> Option<String> {
        None
    }
    /// Whether an output line says the origin, reached over plain HTTP, answered with TLS.
    fn tls_origin(&self, _line: &str) -> bool {
        false
    }
}

/// One program a tunnel runs: setup runs to exit 0, host runs until stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Setup(Command),
    Host(Command),
}

/// The programs that bring a tunnel up, one step at a time.
pub trait Launch {
    /// The first step (`None`), or the one after a setup step that exited 0 with this stdout.
    /// `Err` fails the tunnel with that reason.
    fn next(&mut self, setup_stdout: Option<&str>) -> Result<Step, String>;
    /// The provider's id for the tunnel, once known.
    fn remote_id(&self) -> Option<&str> {
        None
    }
    /// The HTTPS port the tunnel listens on, when the provider assigns one.
    fn https_port(&self) -> Option<u16> {
        None
    }
}

/// A launch with no setup: just the host command.
pub struct HostOnly(pub Command);

impl Launch for HostOnly {
    fn next(&mut self, _setup_stdout: Option<&str>) -> Result<Step, String> {
        Ok(Step::Host(self.0.clone()))
    }
}

pub fn provider(id: ProviderId) -> &'static dyn Provider {
    match id {
        ProviderId::Cloudflare => &crate::cloudflare::Cloudflare,
        ProviderId::DevTunnels => &crate::devtunnel::DevTunnels,
        ProviderId::Tailscale => &crate::tailscale::Tailscale,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_round_trip() {
        assert_eq!(ProviderId::Cloudflare.as_str(), "cloudflare");
        assert_eq!(ProviderId::parse("cloudflare"), Some(ProviderId::Cloudflare));
        assert_eq!(ProviderId::DevTunnels.as_str(), "devtunnel");
        assert_eq!(ProviderId::parse("devtunnel"), Some(ProviderId::DevTunnels));
        assert_eq!(ProviderId::Tailscale.as_str(), "tailscale");
        assert_eq!(ProviderId::parse("tailscale"), Some(ProviderId::Tailscale));
        assert_eq!(ProviderId::parse("Cloudflare"), None);
        assert_eq!(ProviderId::parse(""), None);
    }

    #[test]
    fn all_lists_every_provider_once() {
        let ids = ProviderId::all();
        assert_eq!(ids, [ProviderId::Cloudflare, ProviderId::DevTunnels, ProviderId::Tailscale]);
        for id in ids {
            assert_eq!(ProviderId::parse(id.as_str()), Some(*id));
        }
    }

    #[test]
    fn cloudflare_names_and_visibility() {
        let p = provider(ProviderId::Cloudflare);
        assert_eq!((p.name(), p.visibilities()[0].label()), ("Cloudflare", "Public"));
        assert!(!p.keeps_url());
    }

    #[test]
    fn every_provider_has_a_one_line_summary() {
        let summaries: Vec<_> = ProviderId::all().iter().map(|id| provider(*id).summary()).collect();
        assert_eq!(
            summaries,
            [
                "Free, no account. A new random URL each start.",
                "Sign in with Microsoft or GitHub. Can keep its URL.",
                "Uses your tailnet; Funnel makes it public.",
            ]
        );
    }

    #[test]
    fn every_provider_offers_a_visibility() {
        for id in ProviderId::all() {
            assert!(!provider(*id).visibilities().is_empty(), "{}", id.as_str());
        }
    }

    #[test]
    fn registry_returns_matching_provider() {
        let p = provider(ProviderId::Cloudflare);
        assert_eq!(p.id(), ProviderId::Cloudflare);
        assert_eq!(p.program(), "cloudflared");
        assert_eq!(p.name(), "Cloudflare");
        assert_eq!(p.visibilities(), [Visibility::Public]);
        assert!(!p.local_only());
        assert!(!p.keeps_url());
        assert_eq!(p.visibility_note(Visibility::Public), "Anyone with this link can open it.");
    }

    #[test]
    fn registry_returns_dev_tunnels() {
        let p = provider(ProviderId::DevTunnels);
        assert_eq!(p.id(), ProviderId::DevTunnels);
        assert_eq!(p.name(), "Dev Tunnels");
        assert_eq!(p.program(), "devtunnel");
        assert_eq!(p.visibilities(), [Visibility::Private, Visibility::Tenant, Visibility::Public]);
        assert!(p.local_only());
        assert!(p.keeps_url());
    }
}
