//! What the user is told: notification texts and buttons, built without the host.

use crate::failure::Fix;
use crate::messages;
use crate::provider::Provider;
use crate::tunnel::{Tunnel, Visibility};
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
        body: messages::live_body(url, provider.visibility_note(Visibility::Public), copied),
        actions: vec![
            NotificationAction::new(messages::COPY_LINK, "copy-url").argument(id),
            NotificationAction::new(messages::OPEN_IN_BROWSER, "open-url").argument(id),
        ],
    }
}

/// A share that failed. `retry` is the id of the tunnel to start again, when there is one.
pub(crate) fn failed(label: &str, body: &str, retry: Option<&str>, fixes: &[Fix], provider: &dyn Provider) -> Message {
    let retry = retry.map(|id| NotificationAction::new(messages::RETRY, "retry").argument(id));
    let fixes = fixes.iter().map(|fix| match fix {
        Fix::OpenPermissions => NotificationAction::new(messages::OPEN_PERMISSIONS, "open-permissions"),
        Fix::Install => NotificationAction::new(messages::install(provider.program()), "install-cli")
            .argument(provider.id().as_str()),
    });
    Message {
        level: NotificationLevel::Error,
        title: messages::share_failed(label),
        body: body.to_string(),
        actions: retry.into_iter().chain(fixes).take(MAX_BUTTONS).collect(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ProviderId, provider};
    use crate::target::parse;
    use crate::tunnel::Status;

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
            output: Vec::new(),
            run_lines: 0,
            from_window: true,
            visibility: Visibility::Public,
            keep_url: false,
            devtunnel_id: None,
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
    fn config_warning_message() {
        let m = config_warning("~/.cloudflared/config.yml");
        assert_eq!(m.level, NotificationLevel::Warning);
        assert_eq!(m.title, "cloudflared config may override this tunnel");
        assert_eq!(m.body, "~/.cloudflared/config.yml has ingress rules, which override --url: visitors may get 404s.");
        assert!(m.actions.is_empty());
    }
}
