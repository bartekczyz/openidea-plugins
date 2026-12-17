//! Tunnel: shares a local port with a public link through a tunnel CLI.

// Remove with the tool window wiring (Task 2): protocol, window and the supervisor/tunnel
// additions are only used by tests until then.
#![cfg_attr(not(test), allow(dead_code))]

mod cloudflare;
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
mod window;

use crate::cloudflare::{CONFIG_DIRS, CONFIG_FILES, has_ingress_rules};
use crate::failure::classify;
use crate::host_child::HostChild;
use crate::notify::Message;
use crate::provider::{ProviderId, provider};
use crate::supervisor::{Change, Supervisor, TunnelProcess};
use crate::timer::{is_poll_timer, poll_timer_id, root_hash, timer_tunnel};
use openidea_plugin::host::{self, Command};
use openidea_plugin::{Context, Error, Event, EventKind, Invocation, Plugin, Project, register_plugin};
use std::sync::OnceLock;
use std::time::Instant;

/// How often a project's running tunnels are polled.
const POLL_MS: u32 = 1000;

pub struct TunnelPlugin {
    supervisor: Supervisor,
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
        Self { supervisor: Supervisor::default(), clock }
    }

    fn forward_port(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        let (project, root) = window_project(ctx)?;
        let key = last_target_key(&root);
        let last = host::storage::get(&key).ok().flatten();
        let input = host::input(messages::TARGET_PROMPT, last.as_deref())?.ok_or(Error::Cancelled)?;
        let target = target::parse(&input).map_err(Error::Invalid)?;
        self.reap_at_limit(ctx);
        let now = (self.clock)();
        let started = self
            .supervisor
            .start(&root, target.clone(), ProviderId::Cloudflare, true, now, |command| spawn(&project, command));
        if started.is_ok() {
            let _ = host::storage::set(&key, input.trim());
            warn_about_config(&project);
        }
        self.after_start(&project, &root, &target.label(), started, None);
        Ok(None)
    }

    fn retry(&mut self, ctx: &Invocation, id: &str) -> Result<Option<String>, Error> {
        let tunnel = self.supervisor.tunnel(id).ok_or_else(|| Error::NotFound(messages::NO_TUNNEL.into()))?;
        if tunnel.is_active() {
            return Err(Error::Invalid(messages::NOT_RETRYABLE.into()));
        }
        let (root, label) = (tunnel.project.clone(), tunnel.target.label());
        let project = project_for(&root, ctx).ok_or_else(|| Error::NotFound(messages::NO_TUNNEL.into()))?;
        self.reap_at_limit(ctx);
        let now = (self.clock)();
        let started = self.supervisor.retry(id, now, |command| spawn(&project, command));
        self.after_start(&project, &root, &label, started, Some(id));
        Ok(None)
    }

    /// Children the host already killed (a closed window) still count against the limit
    /// until they are polled: poll them all before refusing a start.
    fn reap_at_limit(&mut self, ctx: &Invocation) {
        if self.supervisor.is_full() {
            for id in self.supervisor.all_running_ids() {
                self.poll_tunnel(&id, ctx);
            }
        }
    }

    /// Keeps polling a started tunnel, or tells the user why it failed. `retry` is the
    /// tunnel to offer again when the start itself was refused.
    fn after_start(
        &mut self,
        project: &Project,
        root: &str,
        label: &str,
        started: Result<String, Error>,
        retry: Option<&str>,
    ) {
        match started {
            Ok(id) => self.schedule_poll(Some(project), root, &id),
            Err(error) => report_failure(Some(project), label, &error, retry),
        }
    }

    /// Schedules the tunnel's next poll. Without a timer nothing would poll it, so a
    /// failure stops the tunnel.
    fn schedule_poll(&mut self, project: Option<&Project>, root: &str, id: &str) {
        if let Err(error) = host::schedule(&poll_timer_id(root, id), POLL_MS) {
            self.supervisor.stop(id);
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
            host::cancel_schedule(&poll_timer_id(root, id));
        }
        stopped.len()
    }

    fn url_of(&self, id: Option<&str>) -> Result<String, Error> {
        let url = id.and_then(|id| self.supervisor.tunnel(id)).and_then(|t| t.url.clone());
        url.ok_or_else(|| Error::NotFound(messages::NO_TUNNEL.into()))
    }

    fn on_poll(&mut self, timer: &str, ctx: &Invocation) {
        let Some(id) = timer_tunnel(timer).map(String::from) else { return };
        let Some(root) = self.supervisor.tunnel(&id).map(|t| t.project.clone()) else { return };
        if self.poll_tunnel(&id, ctx) {
            self.schedule_poll(project_for(&root, ctx).as_ref(), &root, &id);
        }
    }

    /// Reads a tunnel's child and announces what changed. Whether it still runs; when it
    /// does not, its timer is cancelled.
    fn poll_tunnel(&mut self, id: &str, ctx: &Invocation) -> bool {
        let changes = self.supervisor.tick_tunnel(id, (self.clock)());
        for change in &changes {
            self.announce(change, ctx);
        }
        let running = self.supervisor.is_running(id);
        if !running && let Some(tunnel) = self.supervisor.tunnel(id) {
            host::cancel_schedule(&poll_timer_id(&tunnel.project, id));
        }
        running
    }

    fn on_project_closed(&mut self, root: &str) {
        self.stop_project(root);
    }

    fn announce(&self, change: &Change, ctx: &Invocation) {
        let (Change::Live { id } | Change::Failed { id }) = change;
        let Some(tunnel) = self.supervisor.tunnel(id) else { return };
        let Some(project) = project_for(&tunnel.project, ctx) else { return };
        match change {
            Change::Live { id } => self.announce_live(&project, id),
            Change::Failed { id } => self.announce_failed(&project, id),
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
        match id {
            "forward-port" => self.forward_port(ctx),
            "stop-all" => self.stop_all(ctx),
            "retry" => self.retry(ctx, arg.unwrap_or_default()),
            "copy-url" => host::copy_to_clipboard(&self.url_of(arg)?).map(|()| None),
            "open-url" => host::open_url(&self.url_of(arg)?).map(|()| None),
            "open-permissions" => host::open_permissions().map(|()| None),
            "install-cli" => open_install_page(arg).map(|()| None),
            _ => Err(format!("unknown command {id}").into()),
        }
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

fn open_install_page(provider_id: Option<&str>) -> Result<(), Error> {
    let id = provider_id.and_then(ProviderId::parse).unwrap_or(ProviderId::Cloudflare);
    host::open_url(provider(id).install_url())
}

register_plugin!(TunnelPlugin);
