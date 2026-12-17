//! The Tunnels tool window: its page's requests, the state pushed to it, and the tab
//! badge and status bar item of the window it belongs to.

use crate::edit::Edit;
use crate::failure::classify;
use crate::login::Begin;
use crate::picks::{self, last_provider_key};
use crate::protocol::{self, FixKind, ProviderState, Request};
use crate::provider::{ProviderId, provider};
use crate::tunnel::Tunnel;
use crate::{
    TunnelPlugin, last_target_key, messages, open_install_page, origin, target, window, window_project, window_root,
};
use openidea_plugin::host;
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{Error, Invocation, Project};

/// The view id, also the id of the window's status bar item.
pub(crate) const VIEW: &str = "tunnels";

/// A page request about a tunnel that is gone, not in this window or not in the state
/// it expected is a race with the page, not a failure: the state that follows corrects it.
fn stale_ok(result: Result<(), Error>) -> Result<(), Error> {
    match result {
        Err(Error::NotFound(_) | Error::Invalid(_)) => Ok(()),
        other => other,
    }
}

fn check_view(view: &str) -> Result<(), Error> {
    if view == VIEW { Ok(()) } else { Err(Error::NotFound(view.into())) }
}

impl Views for TunnelPlugin {
    fn render(&mut self, view: &str, _viewport: Option<Viewport>, _ctx: &Invocation) -> Result<View, Error> {
        check_view(view)?;
        // The window is the plugin's web page; nothing is rendered here.
        Ok(View::message(messages::PAGE_VIEW))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        check_view(view)?;
        let ViewEvent::Message(text) = event else { return Ok(()) };
        // Unknown ops and malformed JSON are ignored, so newer pages keep working.
        let Some(request) = protocol::parse(&text) else { return Ok(()) };
        self.enter(ctx);
        let result = self.dispatch(request, ctx);
        self.refresh(ctx);
        self.persist();
        result
    }
}

impl TunnelPlugin {
    fn dispatch(&mut self, request: Request, ctx: &Invocation) -> Result<(), Error> {
        match request {
            // A (re)loaded page tries every provider again. The refresh after every
            // request posts the state.
            Request::Snapshot => {
                self.unavailable.clear();
                Ok(())
            }
            Request::Detect => {
                let (project, root) = window_project(ctx)?;
                self.detect(&project, &root);
                Ok(())
            }
            Request::Add { target, provider } => self.add(ctx, &target, &provider),
            Request::Start { id } => stale_ok(self.retry(ctx, &id).map(drop)),
            Request::Stop { id } => stale_ok(self.stop_tunnel(ctx, &id)),
            Request::StopAll => self.stop_all(ctx).map(drop),
            Request::Remove { id } => stale_ok(self.remove_tunnel(ctx, &id)),
            Request::Copy { id } => self.live_url(ctx, &id).map_or(Ok(()), |url| host::copy_to_clipboard(&url)),
            Request::Open { id } => self.live_url(ctx, &id).map_or(Ok(()), |url| host::open_url(&url)),
            Request::Fix { provider, fix } => self.fix(&provider, fix),
            Request::Update { id, edit } => stale_ok(self.update(ctx, &id, &edit)),
        }
    }

    /// The URL of a live tunnel of the window; `None` for a stale id.
    fn live_url(&self, ctx: &Invocation, id: &str) -> Option<String> {
        self.url_of(ctx, Some(id)).ok()
    }

    /// Opens a fix for a provider; the next start tries it again.
    fn fix(&mut self, provider_id: &str, fix: FixKind) -> Result<(), Error> {
        if let Some(id) = ProviderId::parse(provider_id) {
            self.unavailable.remove(&id);
        }
        match fix {
            FixKind::Install => open_install_page(Some(provider_id)),
            FixKind::Permissions => host::open_permissions(),
        }
    }

    /// Starts a tunnel the page asked for and replies with `add-result`.
    fn add(&mut self, ctx: &Invocation, input: &str, provider_id: &str) -> Result<(), Error> {
        let (project, root) = window_project(ctx)?;
        let error = self.add_tunnel(ctx, &project, &root, input, provider_id).err();
        host::post_view_message(VIEW, &protocol::add_result_json(&root, error.as_deref()))
    }

    /// Edits a tunnel the page asked for and replies with `update-result`. A change to
    /// where or how a running tunnel is shared restarts it in place.
    fn update(&mut self, ctx: &Invocation, id: &str, edit: &Edit) -> Result<(), Error> {
        let (project, root) = window_project(ctx)?;
        self.tunnel_in(ctx, id)?;
        let edit = self.resolved_edit(id, edit);
        let edited = self.supervisor.edit(id, &edit);
        // Only a keep-URL the user set changes the stored tunnel: a provider switch that
        // drops it (Cloudflare can't keep URLs) leaves a kept Dev Tunnels tunnel alone.
        if edited.is_ok() && edit.keep_url.is_some() {
            self.edited_keep(id, &project);
        }
        let (error, notice) = match edited {
            Err(error) => (Some(error), None),
            Ok(false) => (None, None),
            Ok(true) => {
                self.restart_tunnel(&project, &root, id);
                (None, Some(messages::SETTINGS_CHANGED))
            }
        };
        host::post_view_message(VIEW, &protocol::update_result_json(&root, id, error.as_deref(), notice))
    }

    /// `edit` with its target rewritten to the origin it means for tunnel `id` (see
    /// `origin::resolve_edit`); an edit without a valid target as it is.
    fn resolved_edit(&self, id: &str, edit: &Edit) -> Edit {
        let current = self.supervisor.tunnel(id).map(|t| &t.target);
        let resolved = edit.target.as_deref().zip(current).and_then(|(text, t)| origin::resolve_edit(text, t));
        match resolved {
            Some(target) => Edit { target: Some(target.origin()), ..edit.clone() },
            None => edit.clone(),
        }
    }

    /// Why nothing started, as the page shows it.
    fn add_tunnel(
        &mut self,
        ctx: &Invocation,
        project: &Project,
        root: &str,
        input: &str,
        provider_id: &str,
    ) -> Result<(), String> {
        let target = origin::resolve(input, target::parse(input)?);
        let id = ProviderId::parse(provider_id).ok_or_else(|| messages::UNKNOWN_PROVIDER.to_string())?;
        // A page message can't ask: Dev Tunnels uses the project's last choices.
        let new = picks::remembered(root, target, id)?;
        match self.begin(ctx, project, new) {
            Begin::Started | Begin::SigningIn => {}
            Begin::NotStarted => return Err(messages::SIGN_IN_FAILED.into()),
            Begin::Failed(error) => return Err(classify(&error, provider(id).program()).message),
            Begin::Refused(Error::Invalid(m)) if m == messages::SIGN_IN_BUSY => return Err(m),
            Begin::Refused(_) => return Err(messages::SIGN_IN_FIRST.into()),
        }
        let _ = host::storage::set(&last_target_key(root), input.trim());
        let _ = host::storage::set(&last_provider_key(root), id.as_str());
        Ok(())
    }

    /// Marks a provider unavailable when a start failed for a reason with a fix (refused
    /// or missing); a successful start clears it. An untrusted project is the project's
    /// state, not the provider's.
    pub(crate) fn note_availability(&mut self, id: ProviderId, error: Option<&Error>) {
        let Some(error) = error else {
            self.unavailable.remove(&id);
            return;
        };
        let failure = classify(error, provider(id).program());
        if !failure.fixes.is_empty() {
            self.unavailable.insert(id, failure);
        }
    }

    /// Updates the calling window: its page's state, the tab badge and the status bar item.
    /// Does nothing for a call without a window.
    pub(crate) fn refresh(&self, ctx: &Invocation) {
        let Some(root) = window_root(ctx) else { return };
        self.post_state(&root, true);
        let _ = host::set_view_badge(VIEW, window::badge(self.supervisor.live_count(&root)).as_deref());
        let tunnels: Vec<&Tunnel> = self.supervisor.tunnels_of(&root).collect();
        let _ = match window::status_item(&tunnels) {
            Some((item, menu)) => host::set_window_status_item_menu(VIEW, &item, &menu),
            None => host::remove_window_status_item(VIEW),
        };
    }

    /// Posts the state of the project at `root` to the page; `window` is whether the call
    /// has a window (whose page alone gets it).
    pub(crate) fn post_state(&self, root: &str, window: bool) {
        let tunnels: Vec<&Tunnel> = self.supervisor.tunnels_of(root).collect();
        let providers: Vec<ProviderState> =
            ProviderId::all().iter().map(|id| ProviderState::new(provider(*id), self.unavailable.get(id))).collect();
        let last = host::storage::get(&last_provider_key(root)).ok().flatten();
        let last = last.as_deref().unwrap_or(ProviderId::Cloudflare.as_str());
        let detected = self.suggestions_for(root);
        let state = protocol::state_json(root, window, &tunnels, &providers, last, &detected);
        let _ = host::post_view_message(VIEW, &state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloudflare::Cloudflare;
    use crate::provider::Launch;
    use crate::supervisor::{NewTunnel, TunnelProcess};
    use crate::timer::poll_timer_id;
    use crate::tunnel::Visibility;
    use openidea_plugin::host::Chunk;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::{Plugin, StatusMenuEntry};
    use serde_json::Value;

    const ROOT: &str = "/project";
    const URL: &str = "https://abc-123.trycloudflare.com";

    /// A cloudflared that prints its URL on the first poll and keeps running.
    struct Cloudflared(bool);

    impl TunnelProcess for Cloudflared {
        fn poll(&mut self) -> Result<Chunk, Error> {
            let printed = std::mem::replace(&mut self.0, true);
            let stderr = if printed { String::new() } else { format!("INF |  {URL}  |\n") };
            Ok(Chunk { stdout: String::new(), stderr, status: None })
        }

        fn kill(&mut self) {}
    }

    /// A Cloudflare tunnel of `ROOT` to `target`, not from a window.
    fn cloudflare(target: &str) -> (NewTunnel, Box<dyn Launch>) {
        let target = target::parse(target).unwrap();
        let launch = Cloudflare.launch(&target);
        let visibility = Visibility::Public;
        let new = NewTunnel {
            project: ROOT.into(),
            target,
            provider: ProviderId::Cloudflare,
            visibility,
            keep_url: false,
            from_window: false,
        };
        (new, launch)
    }

    /// A plugin with a live tunnel `t1` in `ROOT`, polled as the IDE would.
    fn live() -> (MockHost, TunnelPlugin) {
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "clipboard", "events"]);
        let mut plugin = TunnelPlugin::with_clock(|| 0);
        // Loads `ROOT`, so the tunnels started here stay.
        plugin.activate(&Default::default()).unwrap();
        let (new, launch) = cloudflare("5173");
        let id = plugin.supervisor.start(new, launch, 0, |_| Ok(Box::new(Cloudflared(false)))).unwrap();
        plugin.schedule_poll(None, ROOT, &id).unwrap();
        let timer = poll_timer_id(ROOT, &id);
        let event = host.fire_timer(&timer).unwrap();
        plugin.handle_events(&[event], &host.invocation());
        (host, plugin)
    }

    #[test]
    fn a_change_reaped_from_another_window_is_shown_by_the_tunnels_own_timer() {
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "clipboard", "events"]);
        let mut plugin = TunnelPlugin::with_clock(|| 0);
        // Loads `ROOT`, so the tunnels started here stay.
        plugin.activate(&Default::default()).unwrap();
        for port in 3000..3008 {
            let (new, launch) = cloudflare(&port.to_string());
            let start = |_: &_| -> Result<Box<dyn TunnelProcess>, Error> { Ok(Box::new(Cloudflared(false))) };
            let id = plugin.supervisor.start(new, launch, 0, start).unwrap();
            plugin.schedule_poll(None, ROOT, &id).unwrap();
        }
        // A start in another project's window polls them all: they go live there.
        host.set_project_root(Some("/other"));
        plugin.reap_at_limit(Some("/other"));
        assert_eq!(plugin.supervisor.live_count(ROOT), 8);
        assert!(host.view_messages().is_empty());

        // Their own window learns it from the next poll, which finds nothing new itself.
        host.set_project_root(Some(ROOT));
        let event = host.fire_timer(&poll_timer_id(ROOT, "t1")).unwrap();
        plugin.handle_events(&[event], &host.invocation());
        assert_eq!(last_state(&host)["tunnels"][7]["status"], "live");
        assert_eq!(host.view_badges().get(VIEW).map(String::as_str), Some("8"));
        assert!(plugin.unshown.iter().all(|id| id != "t1"));

        // Shown once: the next poll without a change posts nothing.
        let posted = host.view_messages().len();
        let event = host.fire_timer(&poll_timer_id(ROOT, "t1")).unwrap();
        plugin.handle_events(&[event], &host.invocation());
        assert_eq!(host.view_messages().len(), posted);
    }

    fn send(host: &MockHost, plugin: &mut TunnelPlugin, json: &str) -> Result<(), Error> {
        plugin.handle(VIEW, ViewEvent::Message(json.into()), &host.invocation())
    }

    fn last_state(host: &MockHost) -> Value {
        let (_, json) = host.view_messages().pop().unwrap();
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn going_live_refreshes_the_window() {
        let (host, _plugin) = live();
        assert_eq!(last_state(&host)["tunnels"][0]["status"], "live");
        assert_eq!(last_state(&host)["tunnels"][0]["url"], URL);
        assert_eq!(host.view_badges().get(VIEW).map(String::as_str), Some("1"));
        let item = host.status_items().remove(VIEW).unwrap();
        assert_eq!(item.tooltip.as_deref(), Some(URL));
        let menu = host.status_menu(VIEW);
        assert_eq!(menu[1], StatusMenuEntry::action("Copy URL", "copy-url").with_argument("t1").with_description(URL));
        assert_eq!(menu[2], StatusMenuEntry::action("Open", "open-url").with_argument("t1"));
    }

    #[test]
    fn copy_and_open_a_live_tunnel() {
        let (host, mut plugin) = live();
        assert_eq!(send(&host, &mut plugin, r#"{"op":"copy","id":"t1"}"#), Ok(()));
        assert_eq!(host.clipboard().as_deref(), Some(URL));
        assert_eq!(send(&host, &mut plugin, r#"{"op":"open","id":"t1"}"#), Ok(()));
        assert_eq!(host.opened_urls(), [URL]);
    }

    #[test]
    fn stopping_the_last_live_tunnel_clears_the_badge_and_the_item() {
        let (host, mut plugin) = live();
        send(&host, &mut plugin, r#"{"op":"stop","id":"t1"}"#).unwrap();
        assert!(host.view_badges().is_empty());
        assert!(!host.status_items().contains_key(VIEW));
        assert!(host.timers().is_empty());
    }

    #[test]
    fn a_failure_to_fix_marks_the_provider_until_a_start_succeeds() {
        let _host = MockHost::install();
        let mut plugin = TunnelPlugin::with_clock(|| 0);
        let id = ProviderId::Cloudflare;
        plugin.note_availability(id, Some(&Error::Failed("boom".into())));
        assert!(plugin.unavailable.is_empty(), "nothing to fix");
        plugin.note_availability(id, Some(&Error::Denied("project is not trusted for process execution".into())));
        assert!(plugin.unavailable.is_empty(), "an untrusted project is not the provider's fault");
        plugin.note_availability(id, Some(&Error::Denied("process:cloudflared".into())));
        assert_eq!(plugin.unavailable[&id].message, messages::not_allowed("cloudflared"));
        plugin.note_availability(id, None);
        assert!(plugin.unavailable.is_empty());
    }

    #[test]
    fn stale_requests_are_not_errors() {
        assert_eq!(stale_ok(Ok(())), Ok(()));
        assert_eq!(stale_ok(Err(Error::NotFound("t9".into()))), Ok(()));
        assert_eq!(stale_ok(Err(Error::Invalid("active".into()))), Ok(()));
        assert_eq!(stale_ok(Err(Error::Failed("boom".into()))), Err(Error::Failed("boom".into())));
        assert_eq!(stale_ok(Err(Error::Denied("x".into()))), Err(Error::Denied("x".into())));
    }
}
