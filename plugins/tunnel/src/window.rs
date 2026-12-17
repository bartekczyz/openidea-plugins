//! What the status bar shows about a project's tunnels (pure).

use crate::messages;
use crate::tunnel::{Status, Tunnel};
use openidea_plugin::{StatusItem, StatusMenuEntry};

/// The status bar item and its menu: `None` when no tunnel is starting or live.
pub(crate) fn status_item(tunnels: &[&Tunnel]) -> Option<(StatusItem, Vec<StatusMenuEntry>)> {
    let active: Vec<&Tunnel> = tunnels.iter().copied().filter(|t| t.is_active()).collect();
    if active.is_empty() {
        return None;
    }
    let urls: Vec<&str> = active.iter().filter_map(|t| t.url.as_deref()).collect();
    let item = StatusItem {
        text: messages::tunnel_count(active.len()),
        tooltip: (!urls.is_empty()).then(|| urls.join("\n")),
        command: Some("show".into()),
    };
    let mut menu: Vec<StatusMenuEntry> = active.iter().flat_map(|t| tunnel_entries(t)).collect();
    menu.push(StatusMenuEntry::Separator);
    menu.push(StatusMenuEntry::action(messages::FORWARD_A_PORT, "forward-port"));
    menu.push(StatusMenuEntry::action(messages::SHOW_TUNNELS, "show"));
    Some((item, menu))
}

fn tunnel_entries(t: &Tunnel) -> Vec<StatusMenuEntry> {
    let action = |label: &str, command: &str| StatusMenuEntry::action(label, command).with_argument(&t.id);
    let mut entries = vec![StatusMenuEntry::Header(t.name.clone())];
    if let (Status::Live, Some(url)) = (t.status, &t.url) {
        entries.push(action(messages::COPY_URL, "copy-url").with_description(url));
        entries.push(action(messages::OPEN, "open-url"));
    }
    entries.push(action(messages::STOP, "stop"));
    entries
}

/// The count shown on the window's tab: `None` at zero.
pub(crate) fn badge(live: usize) -> Option<String> {
    (live > 0).then(|| live.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ProviderId;
    use crate::target::parse;
    use crate::tunnel::Visibility;

    fn tunnel(id: &str, status: Status, url: Option<&str>) -> Tunnel {
        Tunnel {
            id: id.into(),
            name: format!("name-{id}"),
            project: "/p".into(),
            target: parse("3000").unwrap(),
            provider: ProviderId::Cloudflare,
            visibility: Visibility::Public,
            status,
            url: url.map(String::from),
            error: None,
            fixes: Vec::new(),
            output: vec![],
            run_lines: 0,
            keep_url: false,
            devtunnel_id: None,
            output_seq: 0,
            auto_start: false,
            https_port: None,
            from_window: true,
        }
    }

    fn action(label: &str, command: &str, argument: Option<&str>, description: Option<&str>) -> StatusMenuEntry {
        StatusMenuEntry::Action {
            label: label.into(),
            description: description.map(String::from),
            command: command.into(),
            argument: argument.map(String::from),
        }
    }

    fn footer() -> Vec<StatusMenuEntry> {
        vec![
            StatusMenuEntry::Separator,
            action("Forward a Port...", "forward-port", None, None),
            action("Show Tunnels", "show", None, None),
        ]
    }

    #[test]
    fn nothing_active_means_no_item() {
        assert!(status_item(&[]).is_none());
        let (failed, stopped) = (tunnel("t1", Status::Failed, None), tunnel("t2", Status::Stopped, None));
        assert!(status_item(&[&failed, &stopped]).is_none());
    }

    #[test]
    fn one_live_tunnel() {
        let live = tunnel("t1", Status::Live, Some("https://a.trycloudflare.com"));
        let (item, menu) = status_item(&[&live]).unwrap();
        assert_eq!(item.text, "1 tunnel");
        assert_eq!(item.tooltip.as_deref(), Some("https://a.trycloudflare.com"));
        assert_eq!(item.command.as_deref(), Some("show"));
        let mut expected = vec![
            StatusMenuEntry::Header("name-t1".into()),
            action("Copy URL", "copy-url", Some("t1"), Some("https://a.trycloudflare.com")),
            action("Open", "open-url", Some("t1"), None),
            action("Stop", "stop", Some("t1"), None),
        ];
        expected.extend(footer());
        assert_eq!(menu, expected);
    }

    #[test]
    fn starting_tunnels_can_only_be_stopped_and_have_no_tooltip() {
        let starting = tunnel("t1", Status::Starting, None);
        let (item, menu) = status_item(&[&starting]).unwrap();
        assert_eq!((item.text.as_str(), item.tooltip), ("1 tunnel", None));
        assert_eq!(menu[..2], [StatusMenuEntry::Header("name-t1".into()), action("Stop", "stop", Some("t1"), None)]);
        assert_eq!(menu.len(), 2 + footer().len());
    }

    #[test]
    fn several_tunnels_skip_the_finished_ones() {
        let live = tunnel("t1", Status::Live, Some("https://a.trycloudflare.com"));
        let failed = tunnel("t2", Status::Failed, None);
        let starting = tunnel("t3", Status::Starting, None);
        let live2 = tunnel("t4", Status::Live, Some("https://b.trycloudflare.com"));
        let (item, menu) = status_item(&[&live, &failed, &starting, &live2]).unwrap();
        assert_eq!(item.text, "3 tunnels");
        assert_eq!(item.tooltip.as_deref(), Some("https://a.trycloudflare.com\nhttps://b.trycloudflare.com"));
        let headers: Vec<_> = menu
            .iter()
            .filter_map(|e| if let StatusMenuEntry::Header(h) = e { Some(h.as_str()) } else { None })
            .collect();
        assert_eq!(headers, ["name-t1", "name-t3", "name-t4"]);
        assert_eq!(menu.len(), 4 + 2 + 4 + footer().len());
    }

    #[test]
    fn a_full_house_fits_the_menu_limit() {
        let tunnels: Vec<Tunnel> =
            (0..8).map(|i| tunnel(&format!("t{i}"), Status::Live, Some("https://a.trycloudflare.com"))).collect();
        let refs: Vec<&Tunnel> = tunnels.iter().collect();
        let (item, menu) = status_item(&refs).unwrap();
        assert_eq!(item.text, "8 tunnels");
        assert!(menu.len() <= 64, "{}", menu.len());
    }

    #[test]
    fn badge_hides_at_zero() {
        assert_eq!(badge(0), None);
        assert_eq!(badge(1).as_deref(), Some("1"));
        assert_eq!(badge(8).as_deref(), Some("8"));
    }
}
