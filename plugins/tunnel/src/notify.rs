//! What the user is told: notification texts and buttons, built without the host.

use crate::failure::Fix;
use crate::messages;
use crate::provider::Provider;
use crate::tunnel::Tunnel;
use openidea_plugin::{NotificationAction, NotificationLevel};

/// The host shows at most this many buttons.
const MAX_BUTTONS: usize = 3;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Message {
    pub level: NotificationLevel,
    pub title: String,
    pub body: String,
    pub actions: Vec<NotificationAction>,
}

/// A tunnel that got its public URL. `copied` says the link is already on the clipboard.
pub(crate) fn live(tunnel: &Tunnel, url: &str, provider: &dyn Provider, copied: bool) -> Message {
    let id = &tunnel.id;
    Message {
        level: NotificationLevel::Info,
        title: messages::shared(&tunnel.target.label()),
        body: messages::live_body(url, provider.visibility_note(tunnel.visibility), copied),
        actions: vec![
            NotificationAction::new(messages::COPY_LINK, "copy-url").argument(id),
            NotificationAction::new(messages::OPEN_IN_BROWSER, "open-url").argument(id),
        ],
    }
}

/// A tunnel whose local server turned out to speak https, restarting over https. Its link
/// stays only when the provider keeps this tunnel's URL.
pub(crate) fn tls_origin(tunnel: &Tunnel, provider: &dyn Provider) -> Message {
    let link_changes = !(provider.keeps_url() && tunnel.keep_url);
    Message {
        level: NotificationLevel::Info,
        title: messages::uses_https(&tunnel.target.label()),
        body: messages::restarting_over_https(link_changes).into(),
        actions: Vec::new(),
    }
}

/// A share that failed. `retry` is the id of the tunnel to start again, when there is one.
pub(crate) fn failed(label: &str, body: &str, retry: Option<&str>, fixes: &[Fix], provider: &dyn Provider) -> Message {
    let retry_button = retry.map(|id| NotificationAction::new(messages::RETRY, "retry").argument(id));
    let fixes = fixes.iter().map(|fix| fix_button(*fix, retry, provider));
    error(messages::share_failed(label), body, retry_button.into_iter().chain(fixes).collect())
}

/// Signing in to Dev Tunnels failed.
pub(crate) fn sign_in_failed(body: &str, fixes: &[Fix], provider: &dyn Provider) -> Message {
    let buttons = fixes.iter().map(|fix| fix_button(*fix, None, provider)).collect();
    error(messages::SIGN_IN_FAILED.into(), body, buttons)
}

/// Signed in to Dev Tunnels, with nothing left to do.
pub(crate) fn signed_in() -> Message {
    Message {
        level: NotificationLevel::Info,
        title: messages::SIGNED_IN.into(),
        body: String::new(),
        actions: Vec::new(),
    }
}

fn error(title: String, body: &str, mut actions: Vec<NotificationAction>) -> Message {
    actions.truncate(MAX_BUTTONS);
    Message { level: NotificationLevel::Error, title, body: body.to_string(), actions }
}

/// The button of a fix. Signing in retries the tunnel `retry` afterwards; the admin console
/// link is the one tunnel `retry` printed.
fn fix_button(fix: Fix, retry: Option<&str>, provider: &dyn Provider) -> NotificationAction {
    let for_tunnel = |button: NotificationAction| match retry {
        Some(id) => button.argument(id),
        None => button,
    };
    match fix {
        Fix::OpenPermissions => NotificationAction::new(messages::OPEN_PERMISSIONS, "open-permissions"),
        Fix::Install => NotificationAction::new(messages::install(provider.program()), "install-cli")
            .argument(provider.id().as_str()),
        Fix::SignIn => for_tunnel(NotificationAction::new(messages::SIGN_IN, "sign-in")),
        Fix::EnableFeature => for_tunnel(NotificationAction::new(messages::OPEN_ADMIN_CONSOLE, "open-admin")),
    }
}

/// A cloudflared config at `path` that has ingress rules.
pub(crate) fn config_warning(path: &str) -> Message {
    Message {
        level: NotificationLevel::Warning,
        title: messages::CONFIG_WARNING_TITLE.into(),
        body: messages::config_warning(path),
        actions: Vec::new(),
    }
}

/// A stopped Tailscale tunnel whose serve config on `port` is still there.
pub(crate) fn still_served(port: u16, funnel: bool) -> Message {
    Message {
        level: NotificationLevel::Warning,
        title: messages::still_served(port),
        body: messages::turn_off_serve(port, funnel),
        actions: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ProviderId, provider};
    use crate::target::parse;
    use crate::tunnel::{Status, Visibility};

    fn tunnel() -> Tunnel {
        Tunnel {
            id: "t3".into(),
            name: "localhost:5173".into(),
            project: "/p".into(),
            target: parse("5173").unwrap(),
            provider: ProviderId::Cloudflare,
            status: Status::Live,
            url: Some("https://a.trycloudflare.com".into()),
            error: None,
            fixes: Vec::new(),
            output: Vec::new(),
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

    fn cloudflare() -> &'static dyn Provider {
        provider(ProviderId::Cloudflare)
    }

    #[test]
    fn live_message() {
        let m = live(&tunnel(), "https://a.trycloudflare.com", cloudflare(), true);
        assert_eq!(m.level, NotificationLevel::Info);
        assert_eq!(m.title, "localhost:5173 is shared");
        assert_eq!(
            m.body,
            "https://a.trycloudflare.com\nAnyone with this link can open it.\nLink copied to the clipboard."
        );
        assert_eq!(
            m.actions,
            [
                NotificationAction::new("Copy Link", "copy-url").argument("t3"),
                NotificationAction::new("Open in Browser", "open-url").argument("t3"),
            ]
        );
    }

    #[test]
    fn live_message_without_copy() {
        let m = live(&tunnel(), "https://a.trycloudflare.com", cloudflare(), false);
        assert_eq!(m.body, "https://a.trycloudflare.com\nAnyone with this link can open it.");
    }

    #[test]
    fn failed_message_with_retry() {
        let m = failed("localhost:5173", "boom", Some("t3"), &[], cloudflare());
        assert_eq!(
            (m.level, m.title.as_str(), m.body.as_str()),
            (NotificationLevel::Error, "Couldn't share localhost:5173", "boom")
        );
        assert_eq!(m.actions, [NotificationAction::new("Retry", "retry").argument("t3")]);
    }

    #[test]
    fn failed_message_offers_fixes_without_retry() {
        let m = failed("x", "b", None, &[Fix::Install, Fix::OpenPermissions], cloudflare());
        assert_eq!(
            m.actions,
            [
                NotificationAction::new("Install cloudflared", "install-cli").argument("cloudflare"),
                NotificationAction::new("Open Permissions", "open-permissions"),
            ]
        );
    }

    #[test]
    fn failed_message_has_at_most_three_buttons() {
        let m = failed("x", "b", Some("t1"), &[Fix::Install, Fix::OpenPermissions, Fix::Install], cloudflare());
        assert_eq!(m.actions.len(), MAX_BUTTONS);
        assert_eq!(m.actions[0].command, "retry");
    }

    #[test]
    fn live_message_tells_who_can_open_a_dev_tunnel() {
        let t = Tunnel { provider: ProviderId::DevTunnels, visibility: Visibility::Tenant, ..tunnel() };
        let m = live(&t, "https://a-5173.euw.devtunnels.ms", provider(ProviderId::DevTunnels), false);
        assert_eq!(
            m.body,
            "https://a-5173.euw.devtunnels.ms\nPeople in your Microsoft Entra organization can open it, after signing in."
        );
    }

    #[test]
    fn sign_in_fix_retries_the_tunnel() {
        let dt = provider(ProviderId::DevTunnels);
        let m = failed("x", "b", Some("t2"), &[Fix::SignIn, Fix::Install], dt);
        assert_eq!(
            m.actions,
            [
                NotificationAction::new("Retry", "retry").argument("t2"),
                NotificationAction::new("Sign In to Dev Tunnels", "sign-in").argument("t2"),
                NotificationAction::new("Install devtunnel", "install-cli").argument("devtunnel"),
            ]
        );
        let m = failed("x", "b", None, &[Fix::SignIn], dt);
        assert_eq!(m.actions, [NotificationAction::new("Sign In to Dev Tunnels", "sign-in")]);
    }

    #[test]
    fn enable_feature_opens_the_admin_console_of_the_tunnel() {
        let ts = provider(ProviderId::Tailscale);
        let m = failed("x", "b", Some("t4"), &[Fix::EnableFeature], ts);
        assert_eq!(
            m.actions,
            [
                NotificationAction::new("Retry", "retry").argument("t4"),
                NotificationAction::new("Open Admin Console", "open-admin").argument("t4"),
            ]
        );
    }

    #[test]
    fn sign_in_messages() {
        let m =
            sign_in_failed("devtunnel exited with code 1", &[Fix::OpenPermissions], provider(ProviderId::DevTunnels));
        assert_eq!((m.level, m.title.as_str()), (NotificationLevel::Error, "Couldn't sign in to Dev Tunnels"));
        assert_eq!(m.body, "devtunnel exited with code 1");
        assert_eq!(m.actions, [NotificationAction::new("Open Permissions", "open-permissions")]);
        let m = signed_in();
        assert_eq!(
            (m.level, m.title.as_str(), m.actions.len()),
            (NotificationLevel::Info, "Signed in to Dev Tunnels", 0)
        );
    }

    #[test]
    fn config_warning_message() {
        let m = config_warning("~/.cloudflared/config.yml");
        assert_eq!(m.level, NotificationLevel::Warning);
        assert_eq!(m.title, "cloudflared config may override this tunnel");
        assert_eq!(m.body, "~/.cloudflared/config.yml has ingress rules, which override --url: visitors may get 404s.");
        assert!(m.actions.is_empty());
    }

    #[test]
    fn tls_origin_message_says_whether_the_link_changes() {
        let m = tls_origin(&tunnel(), cloudflare());
        assert_eq!((m.level, m.title.as_str()), (NotificationLevel::Info, "localhost:5173 uses https"));
        assert_eq!(m.body, "Restarting the tunnel over https. Its link changes.");
        assert!(m.actions.is_empty());
        let kept = Tunnel { provider: ProviderId::DevTunnels, keep_url: true, ..tunnel() };
        assert_eq!(tls_origin(&kept, provider(ProviderId::DevTunnels)).body, "Restarting the tunnel over https.");
        let not_kept = Tunnel { provider: ProviderId::DevTunnels, ..tunnel() };
        assert!(tls_origin(&not_kept, provider(ProviderId::DevTunnels)).body.ends_with("Its link changes."));
    }

    #[test]
    fn still_served_message() {
        let m = still_served(8443, false);
        assert_eq!(m.level, NotificationLevel::Warning);
        assert_eq!(m.title, "Tailscale still serves port 8443");
        assert_eq!(m.body, "Turn it off with `tailscale serve --https=8443 off`");
        assert!(m.actions.is_empty());
        assert_eq!(still_served(443, true).body, "Turn it off with `tailscale funnel --https=443 off`");
    }
}
