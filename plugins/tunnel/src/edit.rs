//! Editing a tunnel's settings (pure): validation first, then one atomic change.

use crate::messages;
use crate::picks::check_target;
use crate::provider::{Provider, ProviderId, provider};
use crate::target;
use crate::tunnel::{Tunnel, Visibility};
use serde::Deserialize;

/// The fields of a tunnel's details pane. `None` leaves a field as it is.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Edit {
    pub name: Option<String>,
    pub target: Option<String>,
    pub provider: Option<String>,
    pub visibility: Option<String>,
    pub keep_url: Option<bool>,
    pub auto_start: Option<bool>,
}

/// Applies `edit`, or changes nothing and says why. `Ok(true)` when the running
/// tunnel must restart to apply it: it is active and its target, provider or
/// visibility changed.
pub(crate) fn apply(tunnel: &mut Tunnel, edit: &Edit) -> Result<bool, String> {
    let target = match &edit.target {
        Some(text) => target::parse(text)?,
        None => tunnel.target.clone(),
    };
    let provider_id = match &edit.provider {
        Some(id) => ProviderId::parse(id).ok_or(messages::UNKNOWN_PROVIDER)?,
        None => tunnel.provider,
    };
    check_target(provider_id, &target)?;
    let provider = provider(provider_id);
    let (visibility, keep_url) = resolve(provider, edit, tunnel.visibility, tunnel.keep_url)?;
    let old_label = tunnel.target.label();
    let wanted_name = edit.name.as_deref().unwrap_or(&tunnel.name).trim();
    let name =
        if wanted_name.is_empty() || wanted_name == old_label { target.label() } else { wanted_name.to_string() };

    let restart = tunnel.is_active()
        && (target != tunnel.target || provider_id != tunnel.provider || visibility != tunnel.visibility);
    tunnel.name = name;
    tunnel.target = target;
    tunnel.provider = provider_id;
    tunnel.visibility = visibility;
    tunnel.keep_url = keep_url;
    tunnel.auto_start = edit.auto_start.unwrap_or(tunnel.auto_start);
    Ok(restart)
}

/// The visibility and keep-URL setting under `provider`, given the tunnel's current ones.
/// The page names a visibility by its label.
fn resolve(
    provider: &dyn Provider,
    edit: &Edit,
    current: Visibility,
    current_keep: bool,
) -> Result<(Visibility, bool), String> {
    let offered = provider.visibilities();
    let visibility = match &edit.visibility {
        Some(wanted) => offered
            .iter()
            .find(|v| v.label() == wanted)
            .copied()
            .ok_or_else(|| messages::visibility_not_offered(provider.name()))?,
        None => {
            if offered.contains(&current) {
                current
            } else {
                offered[0]
            }
        }
    };
    Ok((visibility, provider.keeps_url() && edit.keep_url.unwrap_or(current_keep)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::INVALID_TARGET;
    use crate::target::parse;
    use crate::tunnel::Status;

    fn tunnel(status: Status) -> Tunnel {
        Tunnel {
            id: "t1".into(),
            name: "localhost:3000".into(),
            project: "/p".into(),
            target: parse("3000").unwrap(),
            provider: ProviderId::Cloudflare,
            status,
            url: None,
            error: None,
            fixes: vec![],
            output: vec![],
            run_lines: 0,
            output_seq: 0,
            auto_start: false,
            from_window: true,
            visibility: Visibility::Public,
            keep_url: false,
            devtunnel_id: None,
            https_port: None,
        }
    }

    fn target_edit(text: &str) -> Edit {
        Edit { target: Some(text.into()), ..Edit::default() }
    }

    #[test]
    fn an_empty_edit_changes_nothing() {
        let mut t = tunnel(Status::Live);
        assert_eq!(apply(&mut t, &Edit::default()), Ok(false));
        assert_eq!(
            (t.name.as_str(), t.target.label(), t.visibility, t.keep_url, t.auto_start),
            ("localhost:3000", "localhost:3000".into(), Visibility::Public, false, false)
        );
    }

    #[test]
    fn an_invalid_target_is_refused_and_nothing_changes() {
        let mut t = tunnel(Status::Live);
        let edit = Edit { name: Some("renamed".into()), auto_start: Some(true), ..target_edit("abc") };
        assert_eq!(apply(&mut t, &edit), Err(INVALID_TARGET.to_string()));
        assert_eq!(
            (t.name.as_str(), t.target.label(), t.auto_start),
            ("localhost:3000", "localhost:3000".into(), false)
        );
    }

    #[test]
    fn an_unknown_provider_is_refused_and_nothing_changes() {
        let mut t = tunnel(Status::Stopped);
        let edit = Edit { provider: Some("ngrok".into()), name: Some("x".into()), ..target_edit("4000") };
        assert_eq!(apply(&mut t, &edit), Err(messages::UNKNOWN_PROVIDER.to_string()));
        assert_eq!((t.name.as_str(), t.target.label()), ("localhost:3000", "localhost:3000".into()));
    }

    #[test]
    fn a_visibility_the_provider_does_not_offer_is_refused() {
        let mut t = tunnel(Status::Live);
        let edit = Edit { visibility: Some("Private".into()), name: Some("x".into()), ..Edit::default() };
        assert_eq!(apply(&mut t, &edit), Err("Cloudflare does not offer that visibility.".to_string()));
        assert_eq!(t.name, "localhost:3000");
    }

    #[test]
    fn an_offered_visibility_is_accepted_without_restart() {
        let mut t = tunnel(Status::Live);
        assert_eq!(apply(&mut t, &Edit { visibility: Some("Public".into()), ..Edit::default() }), Ok(false));
    }

    #[test]
    fn a_changed_target_restarts_an_active_tunnel() {
        for status in [Status::Starting, Status::Live] {
            let mut t = tunnel(status);
            assert_eq!(apply(&mut t, &target_edit("4000")), Ok(true));
            assert_eq!(t.target.label(), "localhost:4000");
        }
    }

    #[test]
    fn the_same_target_in_other_words_does_not_restart() {
        for text in ["3000", " 3000 ", "localhost:3000", "http://localhost:3000", "http://localhost:3000/"] {
            let mut t = tunnel(Status::Live);
            assert_eq!(apply(&mut t, &target_edit(text)), Ok(false), "{text}");
            assert_eq!(t.target, parse("3000").unwrap());
        }
    }

    #[test]
    fn a_scheme_change_restarts() {
        let mut t = tunnel(Status::Live);
        assert_eq!(apply(&mut t, &target_edit("https://localhost:3000")), Ok(true));
    }

    #[test]
    fn stopped_and_failed_tunnels_change_without_restart() {
        for status in [Status::Stopped, Status::Failed] {
            let mut t = tunnel(status);
            assert_eq!(apply(&mut t, &target_edit("4000")), Ok(false));
            assert_eq!(t.target.label(), "localhost:4000");
        }
    }

    #[test]
    fn name_keep_url_and_auto_start_never_restart() {
        let mut t = tunnel(Status::Live);
        let edit = Edit { name: Some("web".into()), keep_url: Some(true), auto_start: Some(true), ..Edit::default() };
        assert_eq!(apply(&mut t, &edit), Ok(false));
        assert_eq!((t.name.as_str(), t.auto_start), ("web", true));
    }

    #[test]
    fn auto_start_is_stored_as_given_and_kept_when_absent() {
        let mut t = tunnel(Status::Stopped);
        apply(&mut t, &Edit { auto_start: Some(true), ..Edit::default() }).unwrap();
        assert!(t.auto_start);
        apply(&mut t, &Edit::default()).unwrap();
        assert!(t.auto_start);
        apply(&mut t, &Edit { auto_start: Some(false), ..Edit::default() }).unwrap();
        assert!(!t.auto_start);
    }

    #[test]
    fn keep_url_is_false_for_a_provider_that_cannot_keep_it() {
        let mut t = tunnel(Status::Stopped);
        t.keep_url = true;
        apply(&mut t, &Edit::default()).unwrap();
        assert!(!t.keep_url);
        apply(&mut t, &Edit { keep_url: Some(true), ..Edit::default() }).unwrap();
        assert!(!t.keep_url);
    }

    #[test]
    fn the_name_is_trimmed() {
        let mut t = tunnel(Status::Stopped);
        apply(&mut t, &Edit { name: Some("  web app  ".into()), ..Edit::default() }).unwrap();
        assert_eq!(t.name, "web app");
    }

    #[test]
    fn an_empty_name_becomes_the_target_label() {
        for blank in ["", "   "] {
            let mut t = tunnel(Status::Stopped);
            t.name = "web".into();
            apply(&mut t, &Edit { name: Some(blank.into()), ..target_edit("4000") }).unwrap();
            assert_eq!(t.name, "localhost:4000", "{blank:?}");
        }
        let mut t = tunnel(Status::Stopped);
        t.name = "web".into();
        apply(&mut t, &Edit { name: Some(String::new()), ..Edit::default() }).unwrap();
        assert_eq!(t.name, "localhost:3000");
    }

    #[test]
    fn an_auto_name_follows_the_new_target() {
        let mut t = tunnel(Status::Stopped);
        apply(&mut t, &target_edit("4000")).unwrap();
        assert_eq!(t.name, "localhost:4000");
        // The page sends the name back unchanged along with the new target.
        let edit = Edit { name: Some("localhost:4000".into()), ..target_edit("host.test:5000") };
        apply(&mut t, &edit).unwrap();
        assert_eq!(t.name, "host.test:5000");
    }

    #[test]
    fn a_custom_name_stays_when_the_target_changes() {
        let mut t = tunnel(Status::Stopped);
        t.name = "web".into();
        apply(&mut t, &target_edit("4000")).unwrap();
        assert_eq!(t.name, "web");
        apply(&mut t, &Edit { name: Some("web".into()), ..target_edit("5000") }).unwrap();
        assert_eq!(t.name, "web");
    }

    #[test]
    fn a_given_name_wins_over_following_the_target() {
        let mut t = tunnel(Status::Stopped);
        apply(&mut t, &Edit { name: Some("api".into()), ..target_edit("4000") }).unwrap();
        assert_eq!(t.name, "api");
    }

    #[test]
    fn the_same_provider_is_not_a_change() {
        let mut t = tunnel(Status::Live);
        assert_eq!(apply(&mut t, &Edit { provider: Some("cloudflare".into()), ..Edit::default() }), Ok(false));
    }

    struct Fake(&'static [Visibility], bool);

    impl Provider for Fake {
        fn id(&self) -> ProviderId {
            ProviderId::Cloudflare
        }
        fn name(&self) -> &'static str {
            "Fake"
        }
        fn visibilities(&self) -> &'static [Visibility] {
            self.0
        }
        fn keeps_url(&self) -> bool {
            self.1
        }
        fn summary(&self) -> &'static str {
            ""
        }
        fn program(&self) -> &'static str {
            "fake"
        }
        fn install_url(&self) -> &'static str {
            ""
        }
        fn url_stream(&self) -> crate::provider::Stream {
            crate::provider::Stream::Stdout
        }
        fn parse_url(&self, _: &str) -> Option<String> {
            None
        }
    }

    use Visibility::{Private, Public, Tenant};

    const RICH: Fake = Fake(&[Private, Tenant, Public], true);
    const PLAIN: Fake = Fake(&[Public], false);
    const NARROW: Fake = Fake(&[Tenant], false);

    #[test]
    fn a_provider_change_keeps_a_visibility_the_new_provider_offers() {
        assert_eq!(resolve(&RICH, &Edit::default(), Public, false), Ok((Public, false)));
        assert_eq!(resolve(&RICH, &Edit::default(), Tenant, false), Ok((Tenant, false)));
        assert_eq!(resolve(&PLAIN, &Edit::default(), Public, false), Ok((Public, false)));
    }

    #[test]
    fn a_provider_change_falls_back_to_the_new_default_visibility() {
        assert_eq!(resolve(&NARROW, &Edit::default(), Private, false), Ok((Tenant, false)));
        assert_eq!(resolve(&PLAIN, &Edit::default(), Tenant, false), Ok((Public, false)));
    }

    #[test]
    fn a_given_visibility_is_named_by_its_label_and_must_be_offered() {
        let edit = Edit { visibility: Some("Tenant".into()), ..Edit::default() };
        assert_eq!(resolve(&RICH, &edit, Private, false), Ok((Tenant, false)));
        assert_eq!(resolve(&PLAIN, &edit, Public, false), Err("Fake does not offer that visibility.".to_string()));
        let raw = Edit { visibility: Some("tenant".into()), ..Edit::default() };
        assert_eq!(resolve(&RICH, &raw, Private, false), Err("Fake does not offer that visibility.".to_string()));
    }

    #[test]
    fn keep_url_survives_only_a_provider_that_keeps_it() {
        let on = Edit { keep_url: Some(true), ..Edit::default() };
        assert_eq!(resolve(&RICH, &Edit::default(), Public, true), Ok((Public, true)));
        assert_eq!(resolve(&RICH, &on, Public, false), Ok((Public, true)));
        assert_eq!(
            resolve(&RICH, &Edit { keep_url: Some(false), ..Edit::default() }, Public, true),
            Ok((Public, false))
        );
        assert_eq!(resolve(&PLAIN, &Edit::default(), Public, true), Ok((Public, false)));
        assert_eq!(resolve(&PLAIN, &on, Public, false), Ok((Public, false)));
    }

    fn dev_tunnel(status: Status) -> Tunnel {
        let mut t = tunnel(status);
        t.provider = ProviderId::DevTunnels;
        t.visibility = Private;
        t
    }

    #[test]
    fn a_dev_tunnel_offers_private_tenant_and_public() {
        for (label, visibility) in [("Private", Private), ("Tenant", Tenant), ("Public", Public)] {
            let mut t = dev_tunnel(Status::Stopped);
            apply(&mut t, &Edit { visibility: Some(label.into()), ..Edit::default() }).unwrap();
            assert_eq!(t.visibility, visibility);
        }
    }

    #[test]
    fn a_visibility_change_restarts_a_running_dev_tunnel() {
        let mut t = dev_tunnel(Status::Live);
        assert_eq!(apply(&mut t, &Edit { visibility: Some("Public".into()), ..Edit::default() }), Ok(true));
        assert_eq!(apply(&mut t, &Edit { visibility: Some("Public".into()), ..Edit::default() }), Ok(false));
    }

    #[test]
    fn keep_url_is_editable_for_a_dev_tunnel_without_restart() {
        let mut t = dev_tunnel(Status::Live);
        assert_eq!(apply(&mut t, &Edit { keep_url: Some(true), ..Edit::default() }), Ok(false));
        assert!(t.keep_url);
        assert_eq!(apply(&mut t, &Edit { keep_url: Some(false), ..Edit::default() }), Ok(false));
        assert!(!t.keep_url);
    }

    #[test]
    fn switching_a_dev_tunnel_to_cloudflare_goes_public_and_drops_keep_url() {
        let mut t = dev_tunnel(Status::Live);
        t.keep_url = true;
        assert_eq!(apply(&mut t, &Edit { provider: Some("cloudflare".into()), ..Edit::default() }), Ok(true));
        assert_eq!((t.provider, t.visibility, t.keep_url), (ProviderId::Cloudflare, Public, false));
    }

    #[test]
    fn switching_to_dev_tunnels_keeps_public_and_may_keep_the_url() {
        let mut t = tunnel(Status::Stopped);
        let edit = Edit { provider: Some("devtunnel".into()), keep_url: Some(true), ..Edit::default() };
        assert_eq!(apply(&mut t, &edit), Ok(false));
        assert_eq!((t.provider, t.visibility, t.keep_url), (ProviderId::DevTunnels, Public, true));
    }

    #[test]
    fn a_dev_tunnel_refuses_a_target_off_this_machine() {
        let mut t = dev_tunnel(Status::Stopped);
        assert_eq!(apply(&mut t, &target_edit("http://example.com:8080")), Err(messages::LOCAL_ONLY.to_string()));
        assert_eq!(t.target.label(), "localhost:3000");
        let mut t = tunnel(Status::Stopped);
        t.target = parse("http://example.com:8080").unwrap();
        let edit = Edit { provider: Some("devtunnel".into()), ..Edit::default() };
        assert_eq!(apply(&mut t, &edit), Err(messages::LOCAL_ONLY.to_string()));
        assert_eq!(t.provider, ProviderId::Cloudflare);
    }
}
