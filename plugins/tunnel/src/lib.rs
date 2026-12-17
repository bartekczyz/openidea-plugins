//! Tunnel: shares a local port with a public link through a tunnel CLI.

mod cleanup;
mod cloudflare;
mod devtunnel;
mod edit;
mod failure;
mod host_child;
mod login;
pub mod messages;
mod notify;
mod picks;
mod ports;
mod protocol;
mod provider;
mod store;
mod supervisor;
mod tailscale;
mod target;
mod timer;
mod tunnel;
mod view;
mod window;

use crate::cleanup::{DELETE_TIMER, Deletions};
use crate::cloudflare::{CONFIG_DIRS, CONFIG_FILES, Cloudflare, has_ingress_rules};
use crate::devtunnel::Setup;
use crate::failure::{Failure, classify};
use crate::host_child::HostChild;
use crate::login::{Begin, LOGIN_TIMER, SignIn};
use crate::notify::Message;
use crate::ports::{ENTER_KEY, LSOF, LSOF_ARGS, ListeningPort, parse_lsof, port_items, suggestions};
use crate::provider::{Launch, ProviderId, provider};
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

/// How often a project's running tunnels (and Dev Tunnels sign-ins and deletions) are polled.
const POLL_MS: u32 = 1000;

pub struct TunnelPlugin {
    supervisor: Supervisor,
    /// Providers that can't run now (refused or missing), and why.
    unavailable: HashMap<ProviderId, Failure>,
    /// Tunnels whose change was found by a poll from another project's window, so their
    /// own window has yet to show it.
    unshown: HashSet<String>,
    deletions: Deletions,
    signing_in: Option<Box<SignIn>>,
    /// Listening ports found when a project's form or picker last opened, by project root.
    /// A project absent has none found (not detected yet, or `lsof` is unavailable).
    detected: HashMap<String, Vec<ListeningPort>>,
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
fn report_failure(project: Option<&Project>, label: &str, error: &Error, retry: Option<&str>, id: ProviderId) {
    let Some(project) = project else { return };
    let provider = provider(id);
    let failure = classify(error, provider.program());
    send(project, &notify::failed(label, &failure.message, retry, &failure.fixes, provider));
}

fn window_project(ctx: &Invocation) -> Result<(Project, String), Error> {
    let project = ctx.project().ok_or_else(|| Error::Invalid(messages::NO_PROJECT.into()))?;
    let root = project.root()?;
    Ok((project, root))
}

/// The ports something listens on in the project's machine. `None` when `lsof` can't tell
/// (refused, not installed, untrusted project, not this OS): suggestions are just hidden.
fn detect_ports(project: &Project) -> Option<Vec<ListeningPort>> {
    let args = LSOF_ARGS.map(String::from);
    // lsof exits with 1 when nothing listens or some files are unreadable: use what it printed.
    let output = project.run_process(LSOF, &args, None).ok()?;
    Some(parse_lsof(&output.stdout))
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
        Self {
            supervisor: Supervisor::default(),
            unavailable: HashMap::new(),
            unshown: HashSet::new(),
            deletions: Deletions::default(),
            signing_in: None,
            detected: HashMap::new(),
            clock,
        }
    }

    /// Looks for listening ports in the project and keeps what it found.
    fn detect(&mut self, project: &Project, root: &str) {
        match detect_ports(project) {
            Some(ports) => self.detected.insert(root.to_string(), ports),
            None => self.detected.remove(root),
        };
    }

    /// The project's detected ports that none of its tunnels forwards yet.
    fn suggestions_for(&self, root: &str) -> Vec<ListeningPort> {
        let targets: Vec<&Target> = self.supervisor.tunnels_of(root).map(|t| &t.target).collect();
        self.detected.get(root).map_or_else(Vec::new, |ports| suggestions(ports, &targets))
    }

    fn forward_port(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        let (project, root) = window_project(ctx)?;
        self.detect(&project, &root);
        let input = self.choose_target(&root)?;
        let target = target::parse(&input).map_err(Error::Invalid)?;
        let new = picks::new_tunnel(&root, target)?;
        let (label, id) = (new.target.label(), new.provider);
        match self.begin(ctx, &project, new) {
            Begin::Started | Begin::SigningIn => {
                let _ = host::storage::set(&last_target_key(&root), input.trim());
            }
            Begin::NotStarted => {}
            Begin::Failed(error) => report_failure(Some(&project), &label, &error, None, id),
            Begin::Refused(error) => return Err(error),
        }
        Ok(None)
    }

    /// What to forward, as the user typed or picked it: one of the listening ports, or
    /// what they enter (straight away when no port is suggested).
    fn choose_target(&self, root: &str) -> Result<String, Error> {
        let ports = self.suggestions_for(root);
        if !ports.is_empty() {
            let key = host::pick(messages::FORWARD_PICK_TITLE, &port_items(&ports))?.ok_or(Error::Cancelled)?;
            if key != ENTER_KEY {
                return Ok(key);
            }
        }
        let last = host::storage::get(&last_target_key(root)).ok().flatten();
        host::input(messages::TARGET_PROMPT, last.as_deref())?.ok_or(Error::Cancelled)
    }

    /// Starts a new tunnel from a window and keeps polling it; warns about a cloudflared
    /// config that would override it. Fails when it can't be polled.
    fn start_tunnel(&mut self, ctx: &Invocation, project: &Project, new: NewTunnel) -> Result<String, Error> {
        let (root, provider_id) = (new.project.clone(), new.provider);
        self.reap_at_limit(ctx);
        let launch = self.launch(&root, &new.target, provider_id, new.visibility, new.keep_url);
        let started = self.supervisor.start(new, launch, (self.clock)(), |command| spawn(project, command));
        self.note_availability(provider_id, started.as_ref().err());
        let id = started?;
        self.schedule_poll(Some(project), &root, &id)?;
        if provider_id == ProviderId::Cloudflare {
            warn_about_config(project);
        }
        Ok(id)
    }

    fn retry(&mut self, ctx: &Invocation, id: &str) -> Result<Option<String>, Error> {
        let tunnel = self.tunnel_in(ctx, id)?;
        if tunnel.is_active() {
            return Err(Error::Invalid(messages::NOT_RETRYABLE.into()));
        }
        let (root, target, provider_id) = (tunnel.project.clone(), tunnel.target.clone(), tunnel.provider);
        let (visibility, keep_url) = (tunnel.visibility, tunnel.keep_url);
        let project = project_for(&root, ctx).ok_or_else(no_tunnel)?;
        self.reap_at_limit(ctx);
        let launch = self.launch(&root, &target, provider_id, visibility, keep_url);
        let started = self.supervisor.retry(id, launch, (self.clock)(), |command| spawn(&project, command));
        self.note_availability(provider_id, started.as_ref().err());
        match started {
            Ok(id) => self.keep_polling(Some(&project), &root, &id),
            Err(error) => report_failure(Some(&project), &target.label(), &error, Some(id), provider_id),
        }
        Ok(None)
    }

    /// Restarts an edited tunnel in place with its new settings and keeps polling it: stops
    /// it (deleting its Dev Tunnels tunnel when not kept, as any stop does), then starts it
    /// through a fresh launch. When that fails the tunnel ends failed, with the user told as
    /// for a retry.
    fn restart_tunnel(&mut self, ctx: &Invocation, project: &Project, root: &str, id: &str) {
        self.stop_one(id, Some(project));
        self.reap_at_limit(ctx);
        let Some(t) = self.supervisor.tunnel(id) else { return };
        let (target, provider_id) = (t.target.clone(), t.provider);
        let launch = self.launch(root, &target, provider_id, t.visibility, t.keep_url);
        let program = provider(provider_id).program();
        let spawn = |command: &Command| spawn(project, command);
        let restarted = self.supervisor.restart(id, launch, (self.clock)(), spawn, |e| classify(e, program));
        self.note_availability(provider_id, restarted.as_ref().err());
        match restarted {
            Ok(id) => self.keep_polling(Some(project), root, &id),
            Err(error) => {
                self.forget_timer(root, id);
                report_failure(Some(project), &target.label(), &error, Some(id), provider_id);
            }
        }
    }

    /// After an edit of a Dev Tunnel: its stored tunnel takes the keep-URL setting, and one
    /// no longer kept is deleted when the tunnel does not run (a running one is when it stops).
    fn edited_keep(&mut self, id: &str, project: &Project) {
        let Some(t) = self.supervisor.tunnel(id).filter(|t| t.provider == ProviderId::DevTunnels) else { return };
        let Some(remote) = t.devtunnel_id.as_deref() else { return };
        if store::set_keep(&t.project, remote, t.keep_url) && !self.supervisor.is_running(id) {
            self.delete_remote(id, Some(project));
        }
    }

    /// How a tunnel comes up. A kept Dev Tunnels tunnel hosts the project's kept tunnel for the
    /// same target that no running tunnel hosts, when there is one (see `store::reuse`).
    fn launch(&self, root: &str, target: &Target, id: ProviderId, v: Visibility, keep: bool) -> Box<dyn Launch> {
        match id {
            ProviderId::Cloudflare => Cloudflare.launch(target),
            ProviderId::DevTunnels => {
                let existing = keep.then(|| store::reuse(root, &target.origin(), v, |id| self.hosts(id))).flatten();
                Box::new(Setup::new(target.clone(), v, existing))
            }
            ProviderId::Tailscale => {
                let port = tailscale::assign_port(v, &self.supervisor.tailscale_ports_in_use(), None)
                    .unwrap_or(tailscale::FUNNEL_PORTS[0]);
                Box::new(tailscale::Serve::new(target, v, port))
            }
        }
    }

    /// Whether a running tunnel hosts the Dev Tunnels tunnel `remote`.
    fn hosts(&self, remote: &str) -> bool {
        let ids = self.supervisor.all_running_ids();
        ids.iter().filter_map(|id| self.supervisor.tunnel(id)).any(|t| t.devtunnel_id.as_deref() == Some(remote))
    }

    /// Children the host already killed (a closed window) still count against the limit
    /// until they are polled: poll them all before refusing a start. The caller's refresh
    /// shows its own project's tunnels; a change to another project's tunnel is left to
    /// its own timer (kept even when it stopped), which shows it in its window.
    fn reap_at_limit(&mut self, ctx: &Invocation) {
        // Finished deletions free their process slot too.
        self.poll_deletions();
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
    /// failure stops the tunnel. `project` is its project, when open.
    fn schedule_poll(&mut self, project: Option<&Project>, root: &str, id: &str) -> Result<(), Error> {
        let scheduled = host::schedule(&poll_timer_id(root, id), POLL_MS);
        if scheduled.is_err() {
            self.stop_one(id, project);
        }
        scheduled
    }

    /// Schedules the tunnel's next poll, or tells the user it stopped.
    fn keep_polling(&mut self, project: Option<&Project>, root: &str, id: &str) {
        if let Err(error) = self.schedule_poll(project, root, id) {
            let Some(t) = self.supervisor.tunnel(id) else { return };
            report_failure(project, &t.target.label(), &error, Some(id), t.provider);
        }
    }

    /// Stops a tunnel and deletes its Dev Tunnels tunnel when it is not kept. Whether it ran.
    fn stop_one(&mut self, id: &str, project: Option<&Project>) -> bool {
        let stopped = self.supervisor.stop(id);
        if stopped {
            self.delete_remote(id, project);
        }
        stopped
    }

    fn stop_all(&mut self, ctx: &Invocation) -> Result<Option<String>, Error> {
        let (project, root) = window_project(ctx)?;
        Ok(Some(messages::stopped(self.stop_project(&root, Some(&project)))))
    }

    /// Stops a project's tunnels, deletes the Dev Tunnels tunnels not kept and cancels their
    /// timers; returns how many. `project` is the project when it is still open.
    fn stop_project(&mut self, root: &str, project: Option<&Project>) -> usize {
        let stopped = self.supervisor.stop_project(root);
        for id in &stopped {
            self.delete_remote(id, project);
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
        self.stop_one(id, project_for(&root, ctx).as_ref());
        self.forget_timer(&root, id);
        Ok(())
    }

    /// Forgets a tunnel, stopping it first.
    fn remove_tunnel(&mut self, ctx: &Invocation, id: &str) -> Result<(), Error> {
        let root = self.tunnel_in(ctx, id)?.project.clone();
        self.stop_one(id, project_for(&root, ctx).as_ref());
        self.forget_timer(&root, id);
        self.supervisor.remove(id);
        Ok(())
    }

    fn url_of(&self, ctx: &Invocation, id: Option<&str>) -> Result<String, Error> {
        let tunnel = self.tunnel_in(ctx, id.unwrap_or_default())?;
        tunnel.url.clone().ok_or_else(no_tunnel)
    }

    /// Polls a tunnel; refreshes the window (the one that started it) when its status
    /// changed, it printed output, a change is still unshown or it no longer runs. A
    /// tunnel that no longer runs is not polled again.
    fn on_poll(&mut self, timer: &str, ctx: &Invocation) {
        let Some(id) = timer_tunnel(timer).map(String::from) else { return };
        let unshown = self.unshown.remove(&id);
        let Some(root) = self.supervisor.tunnel(&id).map(|t| t.project.clone()) else { return };
        let output_seq = self.supervisor.tunnel(&id).map(|t| t.output_seq);
        let changed = self.poll_changed(&id, ctx);
        let new_output = self.supervisor.tunnel(&id).map(|t| t.output_seq) != output_seq;
        if self.supervisor.is_running(&id) {
            self.keep_polling(project_for(&root, ctx).as_ref(), &root, &id);
        }
        if changed || unshown || new_output || !self.supervisor.is_running(&id) {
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
            let project = project_for(&root, ctx).ok_or_else(|| Error::Failed(messages::PROJECT_CLOSED.into()))?;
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
        for id in self.supervisor.stop_project(root) {
            self.delete_remote(&id, None);
        }
        self.detected.remove(root);
        self.post_state(root, false);
    }

    fn announce(&mut self, change: &Change, ctx: &Invocation) {
        let (Change::Live { id } | Change::Failed { id } | Change::Created { id }) = change;
        let Some(tunnel) = self.supervisor.tunnel(id) else { return };
        let project = project_for(&tunnel.project, ctx);
        match change {
            Change::Live { .. } => {
                store::save(tunnel, Some(tunnel.visibility), true);
                if let Some(project) = &project {
                    self.announce_live(project, id);
                }
            }
            Change::Failed { .. } => {
                // Before `announce_failed` forgets a kept tunnel that is gone: deleting it is moot.
                self.delete_remote(id, project.as_ref());
                self.announce_failed(project.as_ref(), id);
            }
            Change::Created { .. } => store::save(tunnel, devtunnel::created_visibility(tunnel.visibility), false),
        }
    }

    fn announce_live(&self, project: &Project, id: &str) {
        let Some((tunnel, url)) = self.supervisor.tunnel(id).and_then(|t| Some((t, t.url.as_deref()?))) else {
            return;
        };
        let copied = tunnel.from_window && host::copy_to_clipboard(url).is_ok();
        send(project, &notify::live(tunnel, url, provider(tunnel.provider), copied));
    }

    /// Tells why a tunnel failed. A kept tunnel that no longer exists is forgotten, so Retry
    /// creates a new one.
    fn announce_failed(&self, project: Option<&Project>, id: &str) {
        let Some(tunnel) = self.supervisor.tunnel(id) else { return };
        if let (true, Some(remote)) = (failure::tunnel_gone(tunnel), &tunnel.devtunnel_id) {
            store::remove(&store::key(&tunnel.project, remote));
        }
        let Some(project) = project else { return };
        let failure = failure::of_tunnel(tunnel);
        let provider = provider(tunnel.provider);
        send(project, &notify::failed(&tunnel.target.label(), &failure.message, Some(id), &failure.fixes, provider));
    }
}

impl Plugin for TunnelPlugin {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        // `events` is a required capability, so this cannot be refused.
        let _ = host::subscribe(EventKind::ProjectClosed);
        self.delete_leftovers();
        Ok(())
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        let result = match id {
            "forward-port" => self.forward_port(ctx),
            "stop-all" => self.stop_all(ctx),
            "stop" => self.stop_tunnel(ctx, arg.unwrap_or_default()).map(|()| None),
            "retry" => self.retry(ctx, arg.unwrap_or_default()),
            "sign-in" => self.sign_in_command(ctx, arg),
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
                Event::Timer(id) if id == LOGIN_TIMER => {
                    self.poll_sign_in(ctx);
                    self.refresh(ctx);
                }
                Event::Timer(id) if id == DELETE_TIMER => self.poll_deletions(),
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
