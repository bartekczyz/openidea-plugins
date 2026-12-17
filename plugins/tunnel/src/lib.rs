//! Tunnel: shares a local port with a public link through a tunnel CLI.

mod cloudflare;
mod failure;
mod host_child;
pub mod messages;
mod notify;
mod provider;
mod supervisor;
mod target;
mod timer;
mod tunnel;

use crate::cloudflare::{CONFIG_DIRS, CONFIG_FILES, has_ingress_rules};
use crate::failure::classify;
use crate::host_child::HostChild;
use crate::notify::Message;
use crate::provider::{ProviderId, provider};
use crate::supervisor::{Change, Supervisor, TunnelProcess};
use crate::timer::{is_poll_timer, poll_timer_id};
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
        let input = host::input(messages::TARGET_PROMPT, None)?.ok_or(Error::Cancelled)?;
        let target = target::parse(&input).map_err(Error::Invalid)?;
        warn_about_config(&project);
        let now = (self.clock)();
        let started = self
            .supervisor
            .start(&root, target.clone(), ProviderId::Cloudflare, true, now, |command| spawn(&project, command));
        self.after_start(&project, &root, &target.label(), started.map(drop), None);
        Ok(None)
    }

    fn retry(&mut self, ctx: &Invocation, id: &str) -> Result<Option<String>, Error> {
        let tunnel = self.supervisor.tunnel(id).ok_or_else(|| Error::NotFound(messages::NO_TUNNEL.into()))?;
        let (root, label) = (tunnel.project.clone(), tunnel.target.label());
        let project = project_for(&root, ctx).ok_or_else(|| Error::NotFound(messages::NO_TUNNEL.into()))?;
        let now = (self.clock)();
        let started = self.supervisor.retry(id, now, |command| spawn(&project, command));
        match started {
            Err(error @ Error::Invalid(_)) if error == Error::Invalid(messages::NOT_RETRYABLE.into()) => Err(error),
            started => {
                self.after_start(&project, &root, &label, started.map(drop), Some(id));
                Ok(None)
            }
        }
    }

    /// Keeps polling after a start, or tells the user why it failed.
    fn after_start(&self, project: &Project, root: &str, label: &str, started: Result<(), Error>, retry: Option<&str>) {
        match started {
            Ok(()) => {
                let _ = host::schedule(&poll_timer_id(root), POLL_MS);
            }
            Err(error) => {
                let provider = provider(ProviderId::Cloudflare);
                let failure = classify(&error, provider.program());
                send(project, &notify::failed(label, &failure.message, retry, &failure.fixes, provider));
            }
        }
    }

    fn stop_all(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        let (_, root) = window_project(ctx)?;
        let stopped = self.supervisor.stop_project(&root);
        host::cancel_schedule(&poll_timer_id(&root));
        Ok(Some(messages::stopped(stopped)))
    }

    fn url_of(&self, id: Option<&str>) -> Result<String, Error> {
        let url = id.and_then(|id| self.supervisor.tunnel(id)).and_then(|t| t.url.clone());
        url.ok_or_else(|| Error::NotFound(messages::NO_TUNNEL.into()))
    }

    fn on_poll(&mut self, timer: &str, ctx: &Invocation) {
        let Some(root) = self.supervisor.projects().into_iter().find(|r| poll_timer_id(r) == timer).map(String::from)
        else {
            return;
        };
        let changes = self.supervisor.tick(&root, (self.clock)());
        if let Some(project) = project_for(&root, ctx) {
            for change in &changes {
                self.announce(&project, change);
            }
        }
        if self.supervisor.has_running(&root) {
            let _ = host::schedule(timer, POLL_MS);
        } else {
            host::cancel_schedule(timer);
        }
    }

    fn on_project_closed(&mut self, root: &str) {
        self.supervisor.stop_project(root);
        host::cancel_schedule(&poll_timer_id(root));
    }

    fn announce(&self, project: &Project, change: &Change) {
        match change {
            Change::Live { id } => self.announce_live(project, id),
            Change::Failed { id } => self.announce_failed(project, id),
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
