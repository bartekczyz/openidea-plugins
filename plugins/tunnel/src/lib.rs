//! Tunnel: shares a local port with a public link through a tunnel CLI.

mod cloudflare;
#[allow(dead_code)] // wired in by the Dev Tunnels plugin commit
mod devtunnel;
mod failure;
mod host_child;
pub mod messages;
mod notify;
mod protocol;
mod provider;
mod supervisor;
mod target;
mod timer;
mod tunnel;
mod view;
mod window;

use crate::cloudflare::{CONFIG_DIRS, CONFIG_FILES, Cloudflare, has_ingress_rules};
use crate::failure::{Failure, classify};
use crate::host_child::HostChild;
use crate::notify::Message;
use crate::provider::{ProviderId, provider};
use crate::supervisor::{Change, NewTunnel, Supervisor, TunnelProcess};
use crate::target::Target;
use crate::timer::{is_poll_timer, poll_timer_id, root_hash, timer_tunnel};
use crate::tunnel::{Tunnel, Visibility};
use crate::view::VIEW;
use openidea_plugin::host::{self, Command};
use openidea_plugin::{Context, Error, Event, EventKind, Invocation, Plugin, Project, register_plugin};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Instant;

/// How often a project's running tunnels are polled.
const POLL_MS: u32 = 1000;

pub struct TunnelPlugin {
    supervisor: Supervisor,
    /// Providers that can't run now (refused or missing), and why.
    unavailable: HashMap<ProviderId, Failure>,
    /// Tunnels whose change was found by a poll from another project's window, so their
    /// own window has yet to show it.
    unshown: HashSet<String>,
    clock: fn() -> u64,
}

impl Default for TunnelPlugin {
    fn default() -> Self {
        Self::with_clock(monotonic_ms)
    }
}

/// Milliseconds since the first call.
fn monotonic_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn spawn(project: &Project, command: &Command) -> Result<Box<dyn TunnelProcess>, Error> {
    let child = host::start(command, Some(project))?;
    Ok(Box::new(HostChild(child)))
}

fn send(project: &Project, message: &Message) {
    let _ = project.notify(message.level, &message.title, &message.body, &message.actions);
}

/// The open project with this root: the window's, or another open one.
fn project_for(root: &str, ctx: &Invocation) -> Option<Project> {
    let same = |p: &Project| p.root().is_ok_and(|r| r == root);
    ctx.project().filter(same).or_else(|| host::projects().ok()?.into_iter().find(same))
}

fn last_target_key(root: &str) -> String {
    format!("last-target:{}", root_hash(root))
}

/// Tells the user a share failed; `retry` is the tunnel they can start again.
fn report_failure(project: Option<&Project>, label: &str, error: &Error, retry: Option<&str>) {
    let Some(project) = project else { return };
    let provider = provider(ProviderId::Cloudflare);
    let failure = classify(error, provider.program());
    send(project, &notify::failed(label, &failure.message, retry, &failure.fixes, provider));
}

fn window_project(ctx: &Invocation) -> Result<(Project, String), Error> {
    let project = ctx.project().ok_or_else(|| Error::Invalid(messages::NO_PROJECT.into()))?;
    let root = project.root()?;
    Ok((project, root))
}

/// Warns when a cloudflared config with ingress rules would override the tunnel.
fn warn_about_config(project: &Project) {
    let paths = CONFIG_DIRS.iter().flat_map(|dir| CONFIG_FILES.iter().map(move |file| format!("{dir}/{file}")));
    for path in paths {
        if host::fs::read_file(&path).is_ok_and(|yaml| has_ingress_rules(&yaml)) {
            send(project, &notify::config_warning(&path));
        }
    }
}

impl TunnelPlugin {
    pub fn with_clock(clock: fn() -> u64) -> Self {
        Self { supervisor: Supervisor::default(), unavailable: HashMap::new(), unshown: HashSet::new(), clock }
    }

    fn forward_port(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        let (project, root) = window_project(ctx)?;
        let last = host::storage::get(&last_target_key(&root)).ok().flatten();
        let input = host::input(messages::TARGET_PROMPT, last.as_deref())?.ok_or(Error::Cancelled)?;
        let target = target::parse(&input).map_err(Error::Invalid)?;
        let label = target.label();
        if let Err(error) = self.start_tunnel(ctx, &project, &root, &input, target, ProviderId::Cloudflare) {
            report_failure(Some(&project), &label, &error, None);
        }
        Ok(None)
    }

    /// Starts a new tunnel from a window and keeps polling it; remembers `input` and warns
    /// about a cloudflared config that would override it. Fails when it can't be polled.
    fn start_tunnel(
        &mut self,
        ctx: &Invocation,
        project: &Project,
        root: &str,
        input: &str,
        target: Target,
        provider_id: ProviderId,
    ) -> Result<String, Error> {
        self.reap_at_limit(ctx);
        let now = (self.clock)();
        let new = NewTunnel {
            project: root.to_string(),
            target: target.clone(),
            provider: provider_id,
            visibility: Visibility::Public,
            keep_url: false,
            from_window: true,
        };
        let launch = Cloudflare.launch(&target);
        let started = self.supervisor.start(new, launch, now, |command| spawn(project, command));
        self.note_availability(provider_id, started.as_ref().err());
        let id = started?;
        self.schedule_poll(root, &id)?;
        let _ = host::storage::set(&last_target_key(root), input.trim());
        warn_about_config(project);
        Ok(id)
    }

    fn retry(&mut self, ctx: &Invocation, id: &str) -> Result<Option<String>, Error> {
        let tunnel = self.tunnel_in(ctx, id)?;
        if tunnel.is_active() {
            return Err(Error::Invalid(messages::NOT_RETRYABLE.into()));
        }
        let (root, label, provider_id) = (tunnel.project.clone(), tunnel.target.label(), tunnel.provider);
        let launch = Cloudflare.launch(&tunnel.target);
        let project = project_for(&root, ctx).ok_or_else(no_tunnel)?;
        self.reap_at_limit(ctx);
        let now = (self.clock)();
        let started = self.supervisor.retry(id, launch, now, |command| spawn(&project, command));
        self.note_availability(provider_id, started.as_ref().err());
        match started {
            Ok(id) => self.keep_polling(Some(&project), &root, &id),
            Err(error) => report_failure(Some(&project), &label, &error, Some(id)),
        }
        Ok(None)
    }

    /// Children the host already killed (a closed window) still count against the limit
    /// until they are polled: poll them all before refusing a start. The caller's refresh
    /// shows its own project's tunnels; a change to another project's tunnel is left to
    /// its own timer (kept even when it stopped), which shows it in its window.
    fn reap_at_limit(&mut self, ctx: &Invocation) {
        if !self.supervisor.is_full() {
            return;
        }
        let window = window_root(ctx);
        for id in self.supervisor.all_running_ids() {
            let changed = self.poll_changed(&id, ctx);
            let Some(root) = self.supervisor.tunnel(&id).map(|t| t.project.clone()) else { continue };
            if window.as_ref() == Some(&root) {
                if !self.supervisor.is_running(&id) {
                    self.forget_timer(&root, &id);
                }
            } else if changed {
                self.unshown.insert(id);
            }
        }
    }

    /// Schedules the tunnel's next poll. Without a timer nothing would poll it, so a
    /// failure stops the tunnel.
    fn schedule_poll(&mut self, root: &str, id: &str) -> Result<(), Error> {
        let scheduled = host::schedule(&poll_timer_id(root, id), POLL_MS);
        if scheduled.is_err() {
            self.supervisor.stop(id);
        }
        scheduled
    }

    /// Schedules the tunnel's next poll, or tells the user it stopped.
    fn keep_polling(&mut self, project: Option<&Project>, root: &str, id: &str) {
        if let Err(error) = self.schedule_poll(root, id) {
            let label = self.supervisor.tunnel(id).map(|t| t.target.label()).unwrap_or_default();
            report_failure(project, &label, &error, Some(id));
        }
    }

    fn stop_all(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        let (_, root) = window_project(ctx)?;
        Ok(Some(messages::stopped(self.stop_project(&root))))
    }

    /// Stops a project's tunnels and cancels their timers; returns how many.
    fn stop_project(&mut self, root: &str) -> usize {
        let stopped = self.supervisor.stop_project(root);
        for id in &stopped {
            self.forget_timer(root, id);
        }
        stopped.len()
    }

    /// Cancels a tunnel's poll timer: nothing will poll or show it from now on.
    fn forget_timer(&mut self, root: &str, id: &str) {
        host::cancel_schedule(&poll_timer_id(root, id));
        self.unshown.remove(id);
    }

    /// Tunnel `id`, when the call may act on it: with a window, only the window's
    /// project's tunnels; others are as good as gone.
    fn tunnel_in(&self, ctx: &Invocation, id: &str) -> Result<&Tunnel, Error> {
        let window = window_root(ctx);
        let visible = |t: &&Tunnel| window.as_deref().is_none_or(|root| t.project == root);
        self.supervisor.tunnel(id).filter(visible).ok_or_else(no_tunnel)
    }

    /// Stops one tunnel and cancels its timer.
    fn stop_tunnel(&mut self, ctx: &Invocation, id: &str) -> Result<(), Error> {
        let root = self.tunnel_in(ctx, id)?.project.clone();
        self.supervisor.stop(id);
        self.forget_timer(&root, id);
        Ok(())
    }

    /// Forgets a tunnel, stopping it first.
    fn remove_tunnel(&mut self, ctx: &Invocation, id: &str) -> Result<(), Error> {
        let root = self.tunnel_in(ctx, id)?.project.clone();
        self.forget_timer(&root, id);
        self.supervisor.remove(id);
        Ok(())
    }

    fn url_of(&self, ctx: &Invocation, id: Option<&str>) -> Result<String, Error> {
        let tunnel = self.tunnel_in(ctx, id.unwrap_or_default())?;
        tunnel.url.clone().ok_or_else(no_tunnel)
    }

    /// Polls a tunnel; refreshes the window (the one that started it) when its status
    /// changed, a change is still unshown or it no longer runs. A tunnel that no longer
    /// runs is not polled again.
    fn on_poll(&mut self, timer: &str, ctx: &Invocation) {
        let Some(id) = timer_tunnel(timer).map(String::from) else { return };
        let unshown = self.unshown.remove(&id);
        let Some(root) = self.supervisor.tunnel(&id).map(|t| t.project.clone()) else { return };
        let changed = self.poll_changed(&id, ctx);
        if self.supervisor.is_running(&id) {
            self.keep_polling(project_for(&root, ctx).as_ref(), &root, &id);
        }
        if changed || unshown || !self.supervisor.is_running(&id) {
            self.refresh(ctx);
        }
    }

    /// Polls a tunnel: whether a window should show it again (its status changed or it
    /// stopped running).
    fn poll_changed(&mut self, id: &str, ctx: &Invocation) -> bool {
        let before = self.supervisor.tunnel(id).map(|t| t.status);
        let running = self.poll_tunnel(id, ctx);
        !running || self.supervisor.tunnel(id).map(|t| t.status) != before
    }

    /// Reads a tunnel's child and announces what changed. Whether it still runs.
    fn poll_tunnel(&mut self, id: &str, ctx: &Invocation) -> bool {
        let Some(root) = self.supervisor.tunnel(id).map(|t| t.project.clone()) else { return false };
        // A setup step's successor runs in the tunnel's project, which must still be open.
        let spawn_next = |command: &Command| {
            let project = project_for(&root, ctx).ok_or_else(|| Error::Invalid(messages::NO_PROJECT.into()))?;
            spawn(&project, command)
        };
        let changes = self.supervisor.tick_tunnel(id, (self.clock)(), spawn_next);
        for change in &changes {
            self.announce(change, ctx);
        }
        self.supervisor.is_running(id)
    }

    /// Stops the project's tunnels but keeps their timers: each fires once more in the
    /// window that started it, which then shows its current project (clearing the badge
    /// and status item when that window now shows another one). The event has no window,
    /// so the state posted here only updates a page still on this project.
    fn on_project_closed(&mut self, root: &str) {
        self.supervisor.stop_project(root);
        self.post_state(root, false);
    }

    fn announce(&self, change: &Change, ctx: &Invocation) {
        let (Change::Live { id } | Change::Failed { id } | Change::Created { id }) = change;
        let Some(tunnel) = self.supervisor.tunnel(id) else { return };
        let Some(project) = project_for(&tunnel.project, ctx) else { return };
        match change {
            Change::Live { id } => self.announce_live(&project, id),
            Change::Failed { id } => self.announce_failed(&project, id),
            Change::Created { .. } => {}
        }
    }

    fn announce_live(&self, project: &Project, id: &str) {
        let Some((tunnel, url)) = self.supervisor.tunnel(id).and_then(|t| Some((t, t.url.as_deref()?))) else {
            return;
        };
        let copied = tunnel.from_window && host::copy_to_clipboard(url).is_ok();
        send(project, &notify::live(tunnel, url, provider(tunnel.provider), copied));
    }

    fn announce_failed(&self, project: &Project, id: &str) {
        let Some(tunnel) = self.supervisor.tunnel(id) else { return };
        let provider = provider(tunnel.provider);
        let body = tunnel.error.as_deref().unwrap_or_default();
        send(project, &notify::failed(&tunnel.target.label(), body, Some(id), &[], provider));
    }
}

impl Plugin for TunnelPlugin {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        // `events` is a required capability, so this cannot be refused.
        let _ = host::subscribe(EventKind::ProjectClosed);
        Ok(())
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        let result = match id {
            "forward-port" => self.forward_port(ctx),
            "stop-all" => self.stop_all(ctx),
            "stop" => self.stop_tunnel(ctx, arg.unwrap_or_default()).map(|()| None),
            "retry" => self.retry(ctx, arg.unwrap_or_default()),
            "copy-url" => self.url_of(ctx, arg).and_then(|url| host::copy_to_clipboard(&url)).map(|()| None),
            "open-url" => self.url_of(ctx, arg).and_then(|url| host::open_url(&url)).map(|()| None),
            "open-permissions" => host::open_permissions().map(|()| None),
            "install-cli" => open_install_page(arg).map(|()| None),
            "show" => host::reveal_view(VIEW).map(|()| None),
            _ => Err(format!("unknown command {id}").into()),
        };
        self.refresh(ctx);
        result
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        for event in events {
            match event {
                Event::Timer(id) if is_poll_timer(id) => self.on_poll(id, ctx),
                Event::ProjectClosed(root) => self.on_project_closed(root),
                _ => {}
            }
        }
    }
}

/// The root of the calling window's project.
fn window_root(ctx: &Invocation) -> Option<String> {
    ctx.project().and_then(|p| p.root().ok())
}

fn no_tunnel() -> Error {
    Error::NotFound(messages::NO_TUNNEL.into())
}

fn open_install_page(provider_id: Option<&str>) -> Result<(), Error> {
    let id = provider_id.and_then(ProviderId::parse).unwrap_or(ProviderId::Cloudflare);
    host::open_url(provider(id).install_url())
}

register_plugin!(TunnelPlugin, views);
