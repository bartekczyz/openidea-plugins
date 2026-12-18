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
mod origin;
mod picks;
mod ports;
mod protocol;
mod provider;
mod saved;
mod serve_check;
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
use crate::ports::{
    ENTER_KEY, LSOF, LSOF_ARGS, ListeningPort, PS, cwd_args, elapsed_args, parse_cwds, parse_elapsed, parse_lsof,
    port_items, rank, suggestions,
};
use crate::provider::{Launch, ProviderId, provider};
use crate::saved::Saved;
use crate::serve_check::{Ended, VERIFY_DELAY_MS, VERIFY_TIMER};
use crate::supervisor::{Change, NewTunnel, Supervisor, TunnelProcess};
use crate::target::{Scheme, Target};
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
    /// HTTPS ports another Tailscale serve config holds, learned from failed tunnels.
    busy_ports: HashSet<u16>,
    /// Stopped Tailscale tunnels whose serve config is checked on `tailscale:verify`.
    serve_checks: serve_check::Pending,
    /// Roots whose saved tunnels are in the supervisor, with the stored value last written
    /// (or loaded) for each.
    loaded: HashMap<String, String>,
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

fn has_root(project: &Project, root: &str) -> bool {
    project.root().is_ok_and(|r| r == root)
}

/// The open project with this root.
fn open_project(root: &str) -> Option<Project> {
    host::projects().ok()?.into_iter().find(|p| has_root(p, root))
}

/// The open project with this root: the window's, or another open one.
fn project_for(root: &str, ctx: &Invocation) -> Option<Project> {
    ctx.project().filter(|p| has_root(p, root)).or_else(|| open_project(root))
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

/// The ports something listens on in the project's machine, with their processes' folders,
/// ranked for the project at `root`. `None` when `lsof` can't tell (refused, not installed,
/// untrusted project, not this OS): suggestions are just hidden.
fn detect_ports(project: &Project, root: &str) -> Option<Vec<ListeningPort>> {
    let args = LSOF_ARGS.map(String::from);
    // lsof exits with 1 when nothing listens or some files are unreadable: use what it printed.
    let output = project.run_process(LSOF, &args, None).ok()?;
    let mut ports = parse_lsof(&output.stdout);
    let cwds = cwd_args(&ports)
        .and_then(|args| project.run_process(LSOF, &args, None).ok())
        .map(|output| parse_cwds(&output.stdout))
        .unwrap_or_default();
    let elapsed = elapsed_times(project, &ports);
    for port in &mut ports {
        port.folder = cwds.get(&port.pid).cloned();
        port.elapsed = elapsed.get(&port.pid).copied();
    }
    Some(rank(ports, root))
}

/// How long each of `ports`' processes has run, from the optional `ps`; empty when it can't
/// tell (refused, failing). Its output is used whatever the exit status: Linux `ps` exits with
/// 1 when a process is gone.
fn elapsed_times(project: &Project, ports: &[ListeningPort]) -> HashMap<u32, u64> {
    elapsed_args(ports)
        .and_then(|args| project.run_process(PS, &args, None).ok())
        .map(|output| parse_elapsed(&output.stdout))
        .unwrap_or_default()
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
            busy_ports: HashSet::new(),
            serve_checks: serve_check::Pending::default(),
            loaded: HashMap::new(),
            clock,
        }
    }

    /// Looks for listening ports in the project and keeps what it found.
    fn detect(&mut self, project: &Project, root: &str) {
        match detect_ports(project, root) {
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
        let new = picks::new_tunnel(&root, target::parse(&input).map_err(Error::Invalid)?)?;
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

    /// What to forward, as the user typed or picked it: one of the listening ports not
    /// hidden, or what they enter (straight away when no such port is suggested).
    fn choose_target(&self, root: &str) -> Result<String, Error> {
        let ports = self.suggestions_for(root);
        if ports.iter().any(|port| !port.hidden) {
            let key = host::pick(messages::FORWARD_PICK_TITLE, &port_items(&ports))?.ok_or(Error::Cancelled)?;
            if key != ENTER_KEY {
                return Ok(key);
            }
        }
        let last = host::storage::get(&last_target_key(root)).ok().flatten();
        host::input(messages::TARGET_PROMPT, last.as_deref())?.ok_or(Error::Cancelled)
    }

    /// Starts a new tunnel from a window (over https when its local server speaks https) and
    /// keeps polling it; warns about a cloudflared config that would override it. Fails when
    /// it can't be polled.
    fn start_tunnel(&mut self, ctx: &Invocation, project: &Project, new: NewTunnel) -> Result<String, Error> {
        let (root, provider_id) = (new.project.clone(), new.provider);
        self.reap_at_limit(window_root(ctx).as_deref());
        let new = NewTunnel { target: origin::resolve(new.target), ..new };
        let launch = self.launch(&root, &new.target, provider_id, new.visibility, new.keep_url, &[])?;
        let started = self.supervisor.start(new, launch, (self.clock)(), |command| spawn(project, command));
        self.note_availability(provider_id, started.as_ref().err());
        let id = started?;
        self.remember_port(&id);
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
        let project = project_for(&tunnel.project, ctx).ok_or_else(no_tunnel)?;
        self.start_again(&project, id, window_root(ctx).as_deref());
        Ok(None)
    }

    /// Starts a stopped or failed tunnel of `project` again in place and keeps polling it; a
    /// failure is told to the project. `window` is the root of the calling window's project,
    /// which the tunnel is then tied to.
    fn start_again(&mut self, project: &Project, id: &str, window: Option<&str>) {
        self.reap_at_limit(window);
        self.probe_origin(id);
        let Some(tunnel) = self.supervisor.tunnel(id) else { return };
        let (root, target, provider_id) = (tunnel.project.clone(), tunnel.target.clone(), tunnel.provider);
        let (visibility, keep_url, taken) = (tunnel.visibility, tunnel.keep_url, failure::busy_ports(tunnel));
        let started = self
            .launch(&root, &target, provider_id, visibility, keep_url, &taken)
            .and_then(|launch| self.supervisor.retry(id, launch, (self.clock)(), |command| spawn(project, command)));
        self.note_availability(provider_id, started.as_ref().err());
        match started {
            Ok(id) => {
                self.supervisor.set_from_window(&id, window.is_some());
                self.remember_port(&id);
                self.keep_polling(Some(project), &root, &id);
            }
            Err(error) => report_failure(Some(project), &target.label(), &error, Some(id), provider_id),
        }
    }

    /// Restarts an edited tunnel in place with its new settings and keeps polling it: stops
    /// it (deleting its Dev Tunnels tunnel when not kept, as any stop does), then starts it
    /// through a fresh launch. When that fails the tunnel ends failed, with the user told as
    /// for a retry.
    fn restart_tunnel(&mut self, project: &Project, root: &str, id: &str) {
        self.stop_one(id, Some(project));
        self.reap_at_limit(Some(root));
        self.probe_origin(id);
        let Some(t) = self.supervisor.tunnel(id) else { return };
        let (target, provider_id) = (t.target.clone(), t.provider);
        let launch = self.launch(root, &target, provider_id, t.visibility, t.keep_url, &[]);
        let program = provider(provider_id).program();
        let spawn = |command: &Command| spawn(project, command);
        let restarted = self.supervisor.restart(id, launch, (self.clock)(), spawn, |e| classify(e, program));
        self.note_availability(provider_id, restarted.as_ref().err());
        match restarted {
            Ok(id) => {
                self.remember_port(&id);
                self.keep_polling(Some(project), root, &id);
            }
            Err(error) => {
                self.forget_timer(root, id);
                report_failure(Some(project), &target.label(), &error, Some(id), provider_id);
            }
        }
    }

    /// Right before tunnel `id` starts: switches it to https when it shares a local http port
    /// whose server now speaks https (see `origin::resolve`), so its launch, saved config and
    /// page all use https.
    fn probe_origin(&mut self, id: &str) {
        let Some(target) = self.supervisor.tunnel(id).map(|t| t.target.clone()) else { return };
        if origin::resolve(target).scheme == Scheme::Https {
            self.supervisor.use_https(id);
        }
    }

    /// After an edit of the keep-URL setting. A Dev Tunnel's stored tunnel takes it, and one no
    /// longer kept is deleted when the tunnel does not run (a running one is when it stops). An
    /// active Tailscale tunnel now kept keeps the port it has; one no longer kept frees its port.
    fn edited_keep(&mut self, id: &str, project: &Project) {
        let Some(t) = self.supervisor.tunnel(id) else { return };
        if t.provider == ProviderId::Tailscale {
            let origin = t.target.origin();
            match (t.keep_url, t.https_port.filter(|_| t.is_active())) {
                (true, Some(port)) => store::save_port(&t.project, &origin, port),
                (true, None) => {}
                (false, _) => store::forget_port(&t.project, &origin),
            }
            return;
        }
        let Some(remote) = t.devtunnel_id.as_deref().filter(|_| t.provider == ProviderId::DevTunnels) else { return };
        if store::set_keep(&t.project, remote, t.keep_url) && !self.supervisor.is_running(id) {
            self.delete_remote(id, Some(project));
        }
    }

    /// How a tunnel comes up. A kept Dev Tunnels tunnel hosts the project's kept tunnel for the
    /// same target that no running tunnel hosts, when there is one (see `store::reuse`). A Tailscale tunnel gets a
    /// free HTTPS port other than the `taken` ones its last run found held (see `tailscale_port`); with none free
    /// the start is refused.
    fn launch(
        &self,
        root: &str,
        target: &Target,
        id: ProviderId,
        v: Visibility,
        keep: bool,
        taken: &[u16],
    ) -> Result<Box<dyn Launch>, Error> {
        Ok(match id {
            ProviderId::Cloudflare => Cloudflare.launch(target),
            ProviderId::DevTunnels => {
                let existing = keep.then(|| store::reuse(root, &target.origin(), v, |id| self.hosts(id))).flatten();
                Box::new(Setup::new(target.clone(), v, existing))
            }
            ProviderId::Tailscale => {
                let port = self.tailscale_port(root, &target.origin(), v, keep, taken)?;
                Box::new(tailscale::Serve::new(target, v, port))
            }
        })
    }

    /// The port a kept Tailscale tunnel kept when free, else a free one that no other config held this
    /// session and no other kept tunnel keeps, when there is one: their URLs stay theirs.
    fn tailscale_port(&self, root: &str, origin: &str, v: Visibility, keep: bool, taken: &[u16]) -> Result<u16, Error> {
        let mut used = self.supervisor.tailscale_ports_in_use();
        used.extend(taken);
        let mut avoid = store::other_kept_ports(root, origin);
        avoid.extend(&self.busy_ports);
        let kept = keep.then(|| store::kept_port(root, origin)).flatten();
        tailscale::assign_port(v, &used, &avoid, kept).map_err(Error::Invalid)
    }

    /// Remembers the HTTPS port of a kept Tailscale tunnel that just started, unless it keeps
    /// another one it may use: that one was taken for now and stays its URL.
    fn remember_port(&self, id: &str) {
        let Some(t) = self.supervisor.tunnel(id) else { return };
        let (ProviderId::Tailscale, true, Some(port)) = (t.provider, t.keep_url, t.https_port) else { return };
        let origin = t.target.origin();
        if store::kept_port(&t.project, &origin).is_none_or(|kept| !tailscale::allows(t.visibility, kept)) {
            store::save_port(&t.project, &origin, port);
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
    /// its own timer (kept even when it stopped), which shows it in its window. `window` is the
    /// root of the calling window's project.
    fn reap_at_limit(&mut self, window: Option<&str>) {
        // Finished deletions free their process slot too.
        self.poll_deletions();
        if !self.supervisor.is_full() {
            return;
        }
        for id in self.supervisor.all_running_ids() {
            let changed = self.poll_changed(&id);
            let Some(root) = self.supervisor.tunnel(&id).map(|t| t.project.clone()) else { continue };
            if window == Some(root.as_str()) {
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

    /// Cleans up after a tunnel that no longer runs: deletes its Dev Tunnels tunnel when it is
    /// not kept and checks that its Tailscale serve config is gone.
    fn tunnel_ended(&mut self, id: &str, project: Option<&Project>) {
        self.delete_remote(id, project);
        self.check_serve_later(id);
    }

    /// Records a stopped Tailscale tunnel's HTTPS port for the `tailscale:verify` check. A tunnel
    /// that failed on its output (port held by another config, Tailscale not running, a feature
    /// to enable) never served its port.
    fn check_serve_later(&mut self, id: &str) {
        let Some(t) = self.supervisor.tunnel(id).filter(|t| t.provider == ProviderId::Tailscale) else { return };
        let Some(port) = t.https_port.filter(|_| tailscale::first_failure(t.run_output()).is_none()) else { return };
        let ended = Ended { root: t.project.clone(), port, funnel: t.visibility == Visibility::Public };
        if host::schedule(VERIFY_TIMER, VERIFY_DELAY_MS).is_ok() {
            self.serve_checks.add(ended);
        }
    }

    /// Warns about each stopped Tailscale tunnel whose serve config outlived it, in its project
    /// when still open. When `tailscale serve status` fails, nothing is said.
    fn verify_serve(&mut self, ctx: &Invocation) {
        let ended: Vec<Ended> =
            self.serve_checks.take().into_iter().filter(|e| project_for(&e.root, ctx).is_some()).collect();
        let Some(project) = ended.first().and_then(|e| project_for(&e.root, ctx)) else { return };
        let Ok(out) = host::run_command(&serve_check::status_command(), Some(&project), None) else { return };
        if out.status != Some(0) {
            return;
        }
        let Some(served) = serve_check::served_ports(&out.stdout) else { return };
        let in_use = self.supervisor.tailscale_ports_in_use();
        for e in serve_check::leftovers(ended, &served, &in_use) {
            if let Some(project) = project_for(&e.root, ctx) {
                send(&project, &notify::still_served(e.port, e.funnel));
            }
        }
    }

    /// Stops a tunnel and deletes its Dev Tunnels tunnel when it is not kept. Whether it ran.
    fn stop_one(&mut self, id: &str, project: Option<&Project>) -> bool {
        let stopped = self.supervisor.stop(id);
        if stopped {
            self.tunnel_ended(id, project);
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
            self.tunnel_ended(id, project);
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

    /// Opens the admin console page a failed Tailscale tunnel printed to enable Funnel or HTTPS.
    fn open_admin(&self, ctx: &Invocation, id: &str) -> Result<(), Error> {
        let link = failure::admin_link(self.tunnel_in(ctx, id)?);
        host::open_url(&link.ok_or_else(|| Error::NotFound(messages::NO_ADMIN_LINK.into()))?)
    }

    fn url_of(&self, ctx: &Invocation, id: Option<&str>) -> Result<String, Error> {
        let tunnel = self.tunnel_in(ctx, id.unwrap_or_default())?;
        tunnel.url.clone().ok_or_else(no_tunnel)
    }

    /// Polls a tunnel; refreshes the window (the one that started it) when its status
    /// changed, it printed output, a change is still unshown or it no longer runs. A
    /// tunnel started without a window (auto-start) has a timer without one: its state is
    /// posted to the page still on its project instead. A tunnel that no longer runs is
    /// not polled again.
    fn on_poll(&mut self, timer: &str, ctx: &Invocation) {
        let Some(id) = timer_tunnel(timer).map(String::from) else { return };
        let unshown = self.unshown.remove(&id);
        // Gone (its project was loaded again): the window shows what replaced it.
        let Some(root) = self.supervisor.tunnel(&id).map(|t| t.project.clone()) else {
            self.refresh(ctx);
            return;
        };
        let output_seq = self.supervisor.tunnel(&id).map(|t| t.output_seq);
        let changed = self.poll_changed(&id);
        let new_output = self.supervisor.tunnel(&id).map(|t| t.output_seq) != output_seq;
        if self.supervisor.is_running(&id) {
            self.keep_polling(project_for(&root, ctx).as_ref(), &root, &id);
        }
        if changed || unshown || new_output || !self.supervisor.is_running(&id) {
            match ctx.project() {
                Some(_) => self.refresh(ctx),
                None => self.post_state(&root, false),
            }
        }
    }

    /// Polls a tunnel: whether a window should show it again (its status changed or it
    /// stopped running).
    fn poll_changed(&mut self, id: &str) -> bool {
        let before = self.supervisor.tunnel(id).map(|t| t.status);
        let running = self.poll_tunnel(id);
        !running || self.supervisor.tunnel(id).map(|t| t.status) != before
    }

    /// Reads a tunnel's child and announces what changed. Whether it still runs.
    fn poll_tunnel(&mut self, id: &str) -> bool {
        let Some(root) = self.supervisor.tunnel(id).map(|t| t.project.clone()) else { return false };
        // A setup step's successor runs in the tunnel's project, which must still be open.
        let spawn_next = |command: &Command| {
            let project = open_project(&root).ok_or_else(|| Error::Failed(messages::PROJECT_CLOSED.into()))?;
            spawn(&project, command)
        };
        let changes = self.supervisor.tick_tunnel(id, (self.clock)(), spawn_next);
        for change in &changes {
            self.announce(change);
        }
        self.supervisor.is_running(id)
    }

    /// Loads (and so auto-starts) the calling window's project.
    fn enter(&mut self, ctx: &Invocation) {
        let Some(project) = ctx.project() else { return };
        let Ok(root) = project.root() else { return };
        self.ensure_loaded(&project, &root, Some(&root));
    }

    /// Once per open period of a project: replaces what is left of its tunnels with the saved
    /// ones, stopped, and starts those that start when the project opens. `window` is the root
    /// of the calling window's project.
    fn ensure_loaded(&mut self, project: &Project, root: &str, window: Option<&str>) {
        if self.loaded.contains_key(root) {
            return;
        }
        self.supervisor.remove_project(root);
        let mut auto = Vec::new();
        for restored in saved::load(root) {
            let auto_start = restored.auto_start;
            let id = self.supervisor.restore(root, restored);
            if auto_start {
                auto.push(id);
            }
        }
        self.loaded.insert(root.to_string(), saved::encode(&saved_of(&self.supervisor, root)));
        for id in auto {
            self.start_again(project, &id, window);
        }
    }

    /// Saves the tunnels of each loaded project that changed since they were last saved.
    fn persist(&mut self) {
        for (root, last) in &mut self.loaded {
            persist_root(&self.supervisor, root, last);
        }
    }

    /// Stops the project's tunnels but keeps their timers: each fires once more in the
    /// window that started it, which then shows its current project (clearing the badge
    /// and status item when that window now shows another one). The event has no window,
    /// so the state posted here only updates a page still on this project. The first call
    /// of the project when it is open again loads its saved tunnels again.
    fn on_project_closed(&mut self, root: &str) {
        for id in self.supervisor.stop_project(root) {
            self.tunnel_ended(&id, None);
        }
        self.detected.remove(root);
        // Earlier events of the same call may have changed them.
        if let Some(mut last) = self.loaded.remove(root) {
            persist_root(&self.supervisor, root, &mut last);
        }
        self.post_state(root, false);
    }

    fn announce(&mut self, change: &Change) {
        let (Change::Live { id } | Change::Failed { id } | Change::Created { id } | Change::TlsOrigin { id }) = change;
        let Some(tunnel) = self.supervisor.tunnel(id) else { return };
        let project = open_project(&tunnel.project);
        match change {
            Change::Live { .. } => {
                store::save(tunnel, Some(tunnel.visibility), true);
                if let Some(project) = &project {
                    self.announce_live(project, id);
                }
            }
            Change::Failed { .. } => {
                self.busy_ports.extend(failure::busy_ports(tunnel));
                // Before `announce_failed` forgets a kept tunnel that is gone: deleting it is moot.
                self.tunnel_ended(id, project.as_ref());
                self.announce_failed(project.as_ref(), id);
            }
            Change::Created { .. } => store::save(tunnel, devtunnel::created_visibility(tunnel.visibility), false),
            Change::TlsOrigin { .. } => {
                if let Some(project) = &project {
                    self.restart_over_https(project, id);
                }
            }
        }
    }

    /// Tells the user a tunnel's local server speaks https and restarts the tunnel, whose
    /// target the supervisor already switched to https, in place.
    fn restart_over_https(&mut self, project: &Project, id: &str) {
        let Some(tunnel) = self.supervisor.tunnel(id) else { return };
        let root = tunnel.project.clone();
        send(project, &notify::tls_origin(tunnel, provider(tunnel.provider)));
        self.restart_tunnel(project, &root, id);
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
    /// Also runs on startup: loads every open project's saved tunnels and starts the ones
    /// that start when the project opens, without a window. An activation from
    /// `on-view:tunnels` (as after an idle reclaim) starts them without a window too.
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        // `events` is a required capability, so this cannot be refused.
        let _ = host::subscribe(EventKind::ProjectClosed);
        self.delete_leftovers();
        for project in host::projects().unwrap_or_default() {
            if let Ok(root) = project.root() {
                self.ensure_loaded(&project, &root, None);
            }
        }
        self.persist();
        Ok(())
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        self.enter(ctx);
        let result = match id {
            "forward-port" => self.forward_port(ctx),
            "stop-all" => self.stop_all(ctx),
            "stop" => self.stop_tunnel(ctx, arg.unwrap_or_default()).map(|()| None),
            "retry" => self.retry(ctx, arg.unwrap_or_default()),
            "sign-in" => self.sign_in_command(ctx, arg),
            "copy-url" => self.url_of(ctx, arg).and_then(|url| host::copy_to_clipboard(&url)).map(|()| None),
            "open-url" => self.url_of(ctx, arg).and_then(|url| host::open_url(&url)).map(|()| None),
            "open-admin" => self.open_admin(ctx, arg.unwrap_or_default()).map(|()| None),
            "open-permissions" => host::open_permissions().map(|()| None),
            "install-cli" => open_install_page(arg).map(|()| None),
            "show" => host::reveal_view(VIEW).map(|()| None),
            _ => Err(format!("unknown command {id}").into()),
        };
        self.refresh(ctx);
        self.persist();
        result
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        self.enter(ctx);
        for event in events {
            match event {
                Event::Timer(id) if is_poll_timer(id) => self.on_poll(id, ctx),
                Event::Timer(id) if id == LOGIN_TIMER => {
                    self.poll_sign_in(ctx);
                    self.refresh(ctx);
                }
                Event::Timer(id) if id == DELETE_TIMER => self.poll_deletions(),
                Event::Timer(id) if id == VERIFY_TIMER => self.verify_serve(ctx),
                Event::ProjectClosed(root) => self.on_project_closed(root),
                _ => {}
            }
        }
        self.persist();
    }
}

/// Saves the tunnels of `root` when they differ from `last`, the value last saved; a failed
/// write is tried again next time.
fn persist_root(supervisor: &Supervisor, root: &str, last: &mut String) {
    let tunnels = saved_of(supervisor, root);
    let value = saved::encode(&tunnels);
    if *last != value && saved::save(root, &tunnels) {
        *last = value;
    }
}

/// The configs of a project's tunnels, as stored.
fn saved_of(supervisor: &Supervisor, root: &str) -> Vec<Saved> {
    supervisor.tunnels_of(root).map(Saved::of).collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Step;
    use openidea_plugin::NotificationAction;
    use openidea_plugin::host::Chunk;
    use openidea_plugin::mock::MockHost;

    const ROOT: &str = "/project";
    // Reconstructed from the tailscale source, not recorded.
    const BUSY: &str = "sending serve config: updating config: listener already exists for port 443\n";
    const ENABLE_LINK: &str = "https://login.tailscale.com/f/funnel?node=nABC123CNTRL";

    /// A tailscale that prints `stdout` and `stderr` on the first poll and keeps running.
    struct Prints(Option<(&'static str, &'static str)>);

    impl TunnelProcess for Prints {
        fn poll(&mut self) -> Result<Chunk, Error> {
            let (stdout, stderr) = self.0.take().unwrap_or_default();
            Ok(Chunk { stdout: stdout.into(), stderr: stderr.into(), status: None })
        }

        fn kill(&mut self) {}
    }

    /// The plugin, activated: the window's project is loaded, so tunnels started here stay.
    fn ide() -> (MockHost, TunnelPlugin) {
        let caps = ["project.read", "storage", "clipboard", "events", "process:tailscale"];
        let host = MockHost::install().with_capabilities(&caps);
        let mut plugin = TunnelPlugin::with_clock(|| 0);
        plugin.activate(&Context::default()).unwrap();
        (host, plugin)
    }

    fn new_tunnel(target: &str, visibility: Visibility) -> NewTunnel {
        let target = target::parse(target).unwrap();
        NewTunnel {
            project: ROOT.into(),
            target,
            provider: ProviderId::Tailscale,
            visibility,
            keep_url: false,
            from_window: true,
        }
    }

    /// Starts a Tailscale tunnel whose child prints `output` (stdout, stderr), then polls it once.
    fn start_printing(
        plugin: &mut TunnelPlugin,
        v: Visibility,
        output: (&'static str, &'static str),
    ) -> (String, bool) {
        let new = new_tunnel("5173", v);
        let launch = plugin.launch(ROOT, &new.target, new.provider, v, false, &[]).unwrap();
        let id = plugin.supervisor.start(new, launch, 0, |_| Ok(Box::new(Prints(Some(output))))).unwrap();
        let running = plugin.poll_tunnel(&id);
        (id, running)
    }

    /// Starts a Tailscale tunnel that fails on its `output` (stdout, stderr).
    fn start_failing(plugin: &mut TunnelPlugin, v: Visibility, output: (&'static str, &'static str)) -> String {
        let (id, running) = start_printing(plugin, v, output);
        assert!(!running);
        id
    }

    /// Starts a Tailscale tunnel that keeps running.
    fn start_running(plugin: &mut TunnelPlugin, v: Visibility) -> String {
        let (id, running) = start_printing(plugin, v, ("Available on the internet:\n", ""));
        assert!(running);
        id
    }

    fn command_of(plugin: &TunnelPlugin, target: &str, v: Visibility) -> (Vec<String>, Option<u16>) {
        let mut launch =
            plugin.launch(ROOT, &target::parse(target).unwrap(), ProviderId::Tailscale, v, false, &[]).unwrap();
        let Ok(Step::Host(command)) = launch.next(None) else { panic!("a host step") };
        (std::iter::once(command.program).chain(command.args).collect(), launch.https_port())
    }

    #[test]
    fn tailscale_launches_serve_or_funnel_on_a_free_port() {
        let (_host, plugin) = ide();
        let (args, port) = command_of(&plugin, "5173", Visibility::Tailnet);
        assert_eq!(args, ["tailscale", "serve", "--https=443", "http://localhost:5173"]);
        assert_eq!(port, Some(443));
        let (args, _) = command_of(&plugin, "3000", Visibility::Public);
        assert_eq!(args, ["tailscale", "funnel", "--https=443", "http://localhost:3000"]);
    }

    #[test]
    fn a_busy_port_is_skipped_on_retry() {
        let (host, mut plugin) = ide();
        let id = start_failing(&mut plugin, Visibility::Tailnet, ("", BUSY));
        assert_eq!(plugin.supervisor.tunnel(&id).unwrap().https_port, Some(443));
        let errors = host.project_notifications();
        assert!(errors[0].1.notification.body.starts_with("HTTPS port 443 is already served"));
        assert_eq!(errors[0].1.actions, [NotificationAction::new("Retry", "retry").argument(&id)]);

        assert_eq!(plugin.retry(&host.invocation(), &id), Ok(None));
        assert_eq!(plugin.supervisor.tunnel(&id).unwrap().https_port, Some(8443));
        // A new tunnel skips it too.
        assert_eq!(command_of(&plugin, "3000", Visibility::Public).1, Some(10000));
    }

    #[test]
    fn a_tunnel_that_failed_on_its_output_is_not_checked() {
        let (host, mut plugin) = ide();
        start_failing(&mut plugin, Visibility::Tailnet, ("", BUSY));
        start_failing(&mut plugin, Visibility::Tailnet, ("", "Tailscale is stopped.\n"));
        let link = "https://login.tailscale.com/f/funnel?node=nABC123CNTRL\n";
        start_failing(&mut plugin, Visibility::Public, (link, ""));
        assert!(!host.timers().contains_key(VERIFY_TIMER));
        let id = start_running(&mut plugin, Visibility::Public);
        assert!(plugin.stop_one(&id, None));
        assert!(host.timers().contains_key(VERIFY_TIMER));
    }

    #[test]
    fn a_busy_port_is_used_last_and_never_by_its_retry() {
        let (host, mut plugin) = ide();
        let id = start_failing(&mut plugin, Visibility::Public, ("", BUSY));
        // 443 is avoided while 8443 and 10000 are free.
        start_running(&mut plugin, Visibility::Public);
        start_running(&mut plugin, Visibility::Public);
        assert_eq!(command_of(&plugin, "3000", Visibility::Public).1, Some(443));

        // The tunnel that found it taken can't have it: no port left, refused without spawning.
        assert_eq!(plugin.retry(&host.invocation(), &id), Ok(None));
        assert!(!plugin.supervisor.is_running(&id));
        let (_, last) = host.project_notifications().pop().unwrap();
        assert_eq!(last.notification.body, messages::no_free_port(Visibility::Public));
        assert_eq!(last.actions, [NotificationAction::new("Retry", "retry").argument(&id)]);
    }

    #[test]
    fn an_enable_link_opens_the_admin_console() {
        let (host, mut plugin) = ide();
        let stdout = "\nFunnel is not enabled on your tailnet.\n\n         https://login.tailscale.com/f/funnel?node=nABC123CNTRL\n\n";
        let id = start_failing(&mut plugin, Visibility::Public, (stdout, ""));
        let (_, failed) = host.project_notifications().pop().unwrap();
        assert_eq!(failed.notification.body, messages::enable_funnel(ENABLE_LINK));
        assert_eq!(
            failed.actions,
            [
                NotificationAction::new("Retry", "retry").argument(&id),
                NotificationAction::new("Open Admin Console", "open-admin").argument(&id),
            ]
        );
        assert_eq!(plugin.run_command("open-admin", &host.invocation(), Some(&id)), Ok(None));
        assert_eq!(host.opened_urls(), [ENABLE_LINK]);
    }

    #[test]
    fn not_running_offers_only_retry() {
        let (host, mut plugin) = ide();
        let id = start_failing(&mut plugin, Visibility::Tailnet, ("", "Tailscale is stopped.\n"));
        let (_, failed) = host.project_notifications().pop().unwrap();
        assert_eq!(failed.notification.body, messages::TAILSCALE_NOT_RUNNING);
        assert_eq!(failed.actions, [NotificationAction::new("Retry", "retry").argument(&id)]);
        let none = plugin.run_command("open-admin", &host.invocation(), Some(&id));
        assert_eq!(none, Err(Error::NotFound(messages::NO_ADMIN_LINK.into())));
        assert!(host.opened_urls().is_empty());
    }

    #[test]
    fn an_auto_start_is_tied_to_the_window_that_loaded_it() {
        let (host, _) = ide();
        let s = Saved {
            name: "web".into(),
            target: "http://localhost:5173".into(),
            provider: "tailscale".into(),
            visibility: "tailnet".into(),
            keep_url: false,
            auto_start: true,
            devtunnel_id: None,
            tailscale_https_port: None,
        };
        saved::save(ROOT, &[s]);
        let started = |plugin: &TunnelPlugin| {
            let t = plugin.supervisor.tunnels_of(ROOT).next().unwrap();
            assert!(plugin.supervisor.is_running(&t.id));
            t.from_window
        };

        let mut plugin = TunnelPlugin::with_clock(|| 0);
        plugin.activate(&Context::default()).unwrap();
        assert!(!started(&plugin), "the startup has no window");

        plugin.on_project_closed(ROOT);
        plugin.enter(&host.invocation());
        assert!(started(&plugin));
    }

    #[test]
    fn a_change_in_the_call_that_closes_the_project_is_saved() {
        let (host, mut plugin) = ide();
        let id = start_running(&mut plugin, Visibility::Tailnet);
        plugin.persist();
        let rename = crate::edit::Edit { name: Some("web".into()), ..Default::default() };
        plugin.supervisor.edit(&id, &rename).unwrap();
        let closed = Event::ProjectClosed(ROOT.into());
        plugin.handle_events(&[closed], &host.invocation());
        assert_eq!(saved::load(ROOT)[0].name, "web");
    }

    #[test]
    fn a_missing_tailscale_mentions_the_app_store_cli() {
        let (host, _plugin) = ide();
        let project = host.invocation().project().unwrap();
        let error = Error::Failed(
            "process:tailscale: `tailscale` was not found on PATH when this permission was allowed.".into(),
        );
        report_failure(Some(&project), "localhost:5173", &error, None, ProviderId::Tailscale);
        let (_, failed) = host.project_notifications().pop().unwrap();
        assert!(failed.notification.body.ends_with(messages::TAILSCALE_APP_CLI), "{}", failed.notification.body);
        assert_eq!(
            failed.actions[0],
            NotificationAction::new("Install tailscale", "install-cli").argument("tailscale")
        );
    }

    /// A mock IDE that may run cloudflared and probe localhost, whose local server speaks https.
    fn https_server() -> (MockHost, TunnelPlugin) {
        let caps = ["project.read", "storage", "clipboard", "events", "process:cloudflared", "net:localhost"];
        let host = MockHost::install().with_capabilities(&caps);
        host.on_fetch(|_| Err(Error::Failed("received fatal alert: HandshakeFailure".into())));
        (host, TunnelPlugin::with_clock(|| 0))
    }

    /// The cloudflared command tunnel `t1` runs.
    fn cloudflared_args(plugin: &TunnelPlugin) -> Vec<String> {
        Cloudflare.command(&plugin.supervisor.tunnel("t1").unwrap().target).args
    }

    const HTTPS_ARGS: [&str; 5] = ["tunnel", "--no-autoupdate", "--no-tls-verify", "--url", "https://localhost:5173"];

    #[test]
    fn forwarding_a_port_of_an_https_server_runs_cloudflared_over_https() {
        let (host, mut plugin) = https_server();
        host.answer_next_prompt(Some(&["5173"]));
        host.answer_next_prompt(Some(&["cloudflare"]));
        assert_eq!(plugin.run_command("forward-port", &host.invocation(), None), Ok(None));
        assert_eq!(cloudflared_args(&plugin), HTTPS_ARGS);
    }

    #[test]
    fn the_forward_form_runs_cloudflared_over_https_too() {
        use openidea_plugin::views::{ViewEvent, Views};
        let (host, mut plugin) = https_server();
        let add = r#"{"op":"add","target":"5173","provider":"cloudflare"}"#;
        plugin.handle(VIEW, ViewEvent::Message(add.into()), &host.invocation()).unwrap();
        assert_eq!(cloudflared_args(&plugin), HTTPS_ARGS);
    }

    const TLS_ORIGIN: &str = include_str!("../tests/fixtures/cloudflared-tls-origin.stderr");
    const URL_LINE: &str = "2026-12-17T10:00:01Z INF |  https://quiet-river-1234.trycloudflare.com  |\n";

    /// A cloudflared that prints `stderr` on the first poll and keeps running until killed.
    struct Cloudflared(Option<String>, std::rc::Rc<std::cell::Cell<bool>>);

    impl TunnelProcess for Cloudflared {
        fn poll(&mut self) -> Result<Chunk, Error> {
            Ok(Chunk { stderr: self.0.take().unwrap_or_default(), ..Chunk::default() })
        }

        fn kill(&mut self) {
            self.1.set(true);
        }
    }

    /// Starts a Cloudflare tunnel of `target` whose cloudflared prints `stderr`, then polls it
    /// once; whether that cloudflared was killed.
    fn poll_cloudflared(plugin: &mut TunnelPlugin, target: &str, stderr: &str) -> bool {
        let target = target::parse(target).unwrap();
        let launch = Cloudflare.launch(&target);
        let new = NewTunnel { provider: ProviderId::Cloudflare, ..new_tunnel("5173", Visibility::Public) };
        let new = NewTunnel { target, ..new };
        let killed = std::rc::Rc::new(std::cell::Cell::new(false));
        let process = Cloudflared(Some(stderr.into()), killed.clone());
        let id = plugin.supervisor.start(new, launch, 0, |_| Ok(Box::new(process))).unwrap();
        assert!(plugin.poll_tunnel(&id));
        killed.get()
    }

    /// The titles of the notices sent, oldest first.
    fn titles(host: &MockHost) -> Vec<String> {
        host.project_notifications().into_iter().map(|(_, n)| n.notification.title).collect()
    }

    #[test]
    fn a_tls_origin_restarts_cloudflared_over_https_once() {
        let (host, mut plugin) = https_server();
        assert!(poll_cloudflared(&mut plugin, "5173", &format!("{URL_LINE}{TLS_ORIGIN}")));
        // Killed and started again in place over https, once for both lines.
        assert_eq!(cloudflared_args(&plugin), HTTPS_ARGS);
        let tunnel = plugin.supervisor.tunnel("t1").unwrap();
        assert_eq!((tunnel.status, tunnel.url.as_deref()), (crate::tunnel::Status::Starting, None));
        assert_eq!(titles(&host), ["localhost:5173 is shared", "localhost:5173 uses https"]);
        let (_, notice) = host.project_notifications().pop().unwrap();
        assert_eq!(notice.notification.body, "Restarting the tunnel over https. Its link changes.");

        // The new cloudflared runs on the host and is polled as before.
        assert!(plugin.poll_tunnel("t1"));
        assert_eq!(plugin.supervisor.tunnel("t1").unwrap().output.last().unwrap(), "started: cloudflared");
        assert_eq!(titles(&host).len(), 2);
    }

    #[test]
    fn an_https_tunnel_ignores_a_tls_origin_line() {
        let (host, mut plugin) = https_server();
        assert!(!poll_cloudflared(&mut plugin, "https://localhost:5173", TLS_ORIGIN));
        assert_eq!(cloudflared_args(&plugin), HTTPS_ARGS);
        assert!(titles(&host).iter().all(|t| !t.ends_with("uses https")), "{:?}", titles(&host));
    }

    #[test]
    fn a_retry_probes_again_and_runs_cloudflared_over_https() {
        let (host, mut plugin) = https_server();
        host.on_fetch(|_| Err(Error::Failed("tcp connect error: Connection refused (os error 61)".into())));
        host.answer_next_prompt(Some(&["5173"]));
        host.answer_next_prompt(Some(&["cloudflare"]));
        plugin.run_command("forward-port", &host.invocation(), None).unwrap();
        plugin.run_command("stop", &host.invocation(), Some("t1")).unwrap();
        // The dev server is up now, over https.
        host.on_fetch(|_| Err(Error::Failed("received fatal alert: HandshakeFailure".into())));
        assert_eq!(plugin.run_command("retry", &host.invocation(), Some("t1")), Ok(None));
        assert!(plugin.supervisor.is_running("t1"));
        assert_eq!(cloudflared_args(&plugin), HTTPS_ARGS);
        assert_eq!(host.requests().len(), 2);
    }

    #[test]
    fn a_plain_http_server_keeps_cloudflared_over_http() {
        let (host, mut plugin) = https_server();
        host.on_fetch(|_| Err(Error::Failed("tcp connect error: Connection refused (os error 61)".into())));
        host.answer_next_prompt(Some(&["5173"]));
        host.answer_next_prompt(Some(&["cloudflare"]));
        plugin.run_command("forward-port", &host.invocation(), None).unwrap();
        assert_eq!(cloudflared_args(&plugin), ["tunnel", "--no-autoupdate", "--url", "http://localhost:5173"]);
    }
}
