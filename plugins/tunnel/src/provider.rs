//! What a tunnel provider (a CLI that publishes a local port) must tell the plugin.

use crate::messages::PUBLIC_LINK_NOTE;
use crate::target::Target;
use openidea_plugin::host::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProviderId {
    Cloudflare,
}

impl ProviderId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
        }
    }

    /// Every provider, in the order a window lists them.
    pub fn all() -> &'static [ProviderId] {
        &[Self::Cloudflare]
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "cloudflare" => Some(Self::Cloudflare),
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
    /// Who can open a link by default, as the window labels it.
    fn visibility(&self) -> &'static str;
    /// The CLI, as in the `process:<program>` capability.
    fn program(&self) -> &'static str;
    fn install_url(&self) -> &'static str;
    fn command(&self, target: &Target) -> Command;
    fn url_stream(&self) -> Stream;
    /// The public URL in one output line, if the line announces it.
    fn parse_url(&self, line: &str) -> Option<String>;
    fn visibility_note(&self) -> &'static str {
        PUBLIC_LINK_NOTE
    }
}

pub fn provider(id: ProviderId) -> &'static dyn Provider {
    match id {
        ProviderId::Cloudflare => &crate::cloudflare::Cloudflare,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_round_trip() {
        assert_eq!(ProviderId::Cloudflare.as_str(), "cloudflare");
        assert_eq!(ProviderId::parse("cloudflare"), Some(ProviderId::Cloudflare));
        assert_eq!(ProviderId::parse("Cloudflare"), None);
        assert_eq!(ProviderId::parse(""), None);
    }

    #[test]
    fn all_lists_every_provider_once() {
        let ids = ProviderId::all();
        assert_eq!(ids, [ProviderId::Cloudflare]);
        for id in ids {
            assert_eq!(ProviderId::parse(id.as_str()), Some(*id));
        }
    }

    #[test]
    fn cloudflare_names_and_visibility() {
        let p = provider(ProviderId::Cloudflare);
        assert_eq!((p.name(), p.visibility()), ("Cloudflare", "Public"));
    }

    #[test]
    fn registry_returns_matching_provider() {
        let p = provider(ProviderId::Cloudflare);
        assert_eq!(p.id(), ProviderId::Cloudflare);
        assert_eq!(p.program(), "cloudflared");
        assert_eq!(p.visibility_note(), "Anyone with this link can open it.");
    }
}
