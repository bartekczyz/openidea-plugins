//! Runs tunnels: owns the children, turns their output into state changes.

use crate::edit::{self, Edit};
use crate::failure::{Failure, classify};
use crate::messages;
use crate::provider::{Launch, Provider, ProviderId, Step, Stream, provider};
use crate::saved::Restored;
use crate::target::{Scheme, Target};
use crate::tunnel::{SETUP_TIMEOUT_MS, Status, Tunnel, URL_TIMEOUT_MS, Visibility};
use openidea_plugin::Error;
use openidea_plugin::host::{Chunk, Command};
use std::collections::HashMap;

/// At most this many children run at once (the host's limit per plugin).
pub const MAX_RUNNING: usize = 8;
/// The most stdout of one setup step kept for the next step.
const MAX_SETUP_STDOUT: usize = 64 * 1024;

/// A running program, as far as the supervisor needs it (the host's `Child`, or a fake).
pub trait TunnelProcess {
    fn poll(&mut self) -> Result<Chunk, Error>;
    fn kill(&mut self);
}

/// What the caller must tell the user about. Each `id` is a tunnel id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Live {
        id: String,
    },
    Failed {
        id: String,
    },
    /// The provider created a tunnel (its id is in `devtunnel_id`) the caller must remember.
    Created {
        id: String,
    },
    /// The local origin, reached over plain HTTP, speaks TLS: the tunnel's target is now
    /// https and the caller must restart it.
    TlsOrigin {
        id: String,
    },
}

/// What a tunnel shares, and how.
pub struct NewTunnel {
    pub project: String,
    pub target: Target,
    pub provider: ProviderId,
    pub visibility: Visibility,
    pub keep_url: bool,
    pub from_window: bool,
}

struct Running {
    process: Box<dyn TunnelProcess>,
    launch: Box<dyn Launch>,
    /// The process is a setup step, not the host.
    setup: bool,
    step_started_ms: u64,
    /// The setup step's stdout so far (at most `MAX_SETUP_STDOUT` bytes).
    setup_stdout: String,
    stdout_partial: String,
    stderr_partial: String,
}

#[derive(Default)]
pub struct Supervisor {
    tunnels: Vec<Tunnel>,
    children: HashMap<String, Running>,
    next_id: u64,
}

impl Supervisor {
    pub fn running_count(&self) -> usize {
        self.children.len()
    }

    /// At the host's limit: no new child may start.
    pub fn is_full(&self) -> bool {
        self.running_count() >= MAX_RUNNING
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.children.contains_key(id)
    }

    /// Starts a tunnel: `spawn` receives the first command of `launch`.
    pub fn start(
        &mut self,
        new: NewTunnel,
        launch: Box<dyn Launch>,
        now_ms: u64,
        spawn: impl FnOnce(&Command) -> Result<Box<dyn TunnelProcess>, Error>,
    ) -> Result<String, Error> {
        if self.is_full() {
            return Err(Error::Invalid(messages::TOO_MANY.into()));
        }
        let running = Running::launch(launch, now_ms, spawn)?;
        self.next_id += 1;
        let id = format!("t{}", self.next_id);
        self.tunnels.push(Tunnel {
            id: id.clone(),
            name: new.target.label(),
            project: new.project,
            target: new.target,
            provider: new.provider,
            status: Status::Starting,
            url: None,
            error: None,
            fixes: Vec::new(),
            output: Vec::new(),
            run_lines: 0,
            from_window: new.from_window,
            visibility: new.visibility,
            keep_url: new.keep_url,
            devtunnel_id: running.launch.remote_id().map(String::from),
            output_seq: 0,
            auto_start: false,
            https_port: running.launch.https_port(),
        });
        self.children.insert(id.clone(), running);
        Ok(id)
    }

    /// Starts a stopped or failed tunnel again in place (same id, position and name)
    /// through a fresh `launch`. When the spawn fails nothing changes.
    pub fn retry(
        &mut self,
        id: &str,
        launch: Box<dyn Launch>,
        now_ms: u64,
        spawn: impl FnOnce(&Command) -> Result<Box<dyn TunnelProcess>, Error>,
    ) -> Result<String, Error> {
        let tunnel = self.tunnel(id).ok_or_else(|| Error::NotFound(id.to_string()))?;
        if tunnel.is_active() {
            return Err(Error::Invalid(messages::NOT_RETRYABLE.into()));
        }
        if self.is_full() {
            return Err(Error::Invalid(messages::TOO_MANY.into()));
        }
        let running = Running::launch(launch, now_ms, spawn)?;
        if let Some(tunnel) = self.tunnels.iter_mut().find(|t| t.id == id) {
            tunnel.restart();
            tunnel.devtunnel_id = running.launch.remote_id().map(String::from);
            tunnel.https_port = running.launch.https_port();
        }
        self.children.insert(id.to_string(), running);
        Ok(id.to_string())
    }

    /// Applies an edit to a tunnel; whether it must restart to apply it. A tunnel that is
    /// gone is left alone.
    pub fn edit(&mut self, id: &str, edit: &Edit) -> Result<bool, String> {
        match self.tunnels.iter_mut().find(|t| t.id == id) {
            Some(tunnel) => edit::apply(tunnel, edit),
            None => Ok(false),
        }
    }

    /// Starts a tunnel the caller just stopped again in place (same id and output) through
    /// a fresh `launch` with the settings it has now. When that fails (or there is no launch)
    /// the tunnel ends failed with `failure(error)`.
    pub fn restart(
        &mut self,
        id: &str,
        launch: Result<Box<dyn Launch>, Error>,
        now_ms: u64,
        spawn: impl FnOnce(&Command) -> Result<Box<dyn TunnelProcess>, Error>,
        failure: impl FnOnce(&Error) -> Failure,
    ) -> Result<String, Error> {
        let restarted = launch.and_then(|launch| self.retry(id, launch, now_ms, spawn));
        if let (Err(error), Some(tunnel)) = (&restarted, self.tunnels.iter_mut().find(|t| t.id == id)) {
            tunnel.fail_to_start(failure(error));
        }
        restarted
    }

    /// Reads the output of one tunnel's child and moves the tunnel along; `spawn` starts
    /// its next step when a setup step finished.
    pub fn tick_tunnel(
        &mut self,
        id: &str,
        now_ms: u64,
        spawn: impl FnOnce(&Command) -> Result<Box<dyn TunnelProcess>, Error>,
    ) -> Vec<Change> {
        let Some(mut running) = self.children.remove(id) else { return Vec::new() };
        let Some(tunnel) = self.tunnels.iter_mut().find(|t| t.id == id) else { return Vec::new() };
        let mut changes = Vec::new();
        if running.tick(tunnel, now_ms, spawn, &mut changes) {
            self.children.insert(id.to_string(), running);
        }
        changes
    }

    /// Ticks every running tunnel of a project (one-step launches only).
    #[cfg(test)]
    fn tick(&mut self, project: &str, now_ms: u64) -> Vec<Change> {
        let ids = self.running_ids(project);
        let no_spawn = |_: &Command| -> Result<Box<dyn TunnelProcess>, Error> { panic!("unexpected spawn") };
        ids.iter().flat_map(|id| self.tick_tunnel(id, now_ms, no_spawn)).collect()
    }

    pub fn stop(&mut self, id: &str) -> bool {
        let Some(mut running) = self.children.remove(id) else { return false };
        running.process.kill();
        self.tunnels.iter_mut().find(|t| t.id == id).is_some_and(Tunnel::stop)
    }

    /// Stops every running tunnel of a project; returns their ids.
    pub fn stop_project(&mut self, project: &str) -> Vec<String> {
        let mut ids = self.running_ids(project);
        ids.retain(|id| self.stop(id));
        ids
    }

    pub fn tunnel(&self, id: &str) -> Option<&Tunnel> {
        self.tunnels.iter().find(|t| t.id == id)
    }

    /// A project's tunnels, oldest first.
    pub fn tunnels_of(&self, project: &str) -> impl Iterator<Item = &Tunnel> {
        self.tunnels.iter().filter(move |t| t.project == project)
    }

    /// Tunnels of a project with a URL.
    pub fn live_count(&self, project: &str) -> usize {
        self.tunnels_of(project).filter(|t| t.status == Status::Live).count()
    }

    /// The HTTPS ports of every active Tailscale tunnel, in every project.
    pub fn tailscale_ports_in_use(&self) -> Vec<u16> {
        let active = |t: &&Tunnel| t.provider == ProviderId::Tailscale && t.is_active();
        self.tunnels.iter().filter(active).filter_map(|t| t.https_port).collect()
    }

    /// Forgets a tunnel, killing its child first. Whether it existed.
    pub fn remove(&mut self, id: &str) -> bool {
        if let Some(mut running) = self.children.remove(id) {
            running.process.kill();
        }
        let before = self.tunnels.len();
        self.tunnels.retain(|t| t.id != id);
        self.tunnels.len() != before
    }

    /// Adds a stopped tunnel of `project` restored from storage; its id.
    pub(crate) fn restore(&mut self, project: &str, r: Restored) -> String {
        self.next_id += 1;
        let id = format!("t{}", self.next_id);
        self.tunnels.push(Tunnel {
            id: id.clone(),
            name: r.name,
            project: project.to_string(),
            target: r.target,
            provider: r.provider,
            status: Status::Stopped,
            url: None,
            error: None,
            fixes: Vec::new(),
            output: Vec::new(),
            run_lines: 0,
            output_seq: 0,
            auto_start: r.auto_start,
            from_window: false,
            visibility: r.visibility,
            keep_url: r.keep_url,
            devtunnel_id: r.devtunnel_id,
            https_port: r.https_port,
        });
        id
    }

    /// Shares tunnel `id`'s target over https from now on: its local server speaks https.
    pub fn use_https(&mut self, id: &str) {
        if let Some(tunnel) = self.tunnels.iter_mut().find(|t| t.id == id) {
            tunnel.target.scheme = Scheme::Https;
        }
    }

    /// Records whether a window started the tunnel's current run.
    pub fn set_from_window(&mut self, id: &str, from_window: bool) {
        if let Some(tunnel) = self.tunnels.iter_mut().find(|t| t.id == id) {
            tunnel.from_window = from_window;
        }
    }

    /// Forgets every tunnel of `project`, killing their children first.
    pub fn remove_project(&mut self, project: &str) {
        let ids: Vec<String> = self.tunnels_of(project).map(|t| t.id.clone()).collect();
        for id in ids {
            self.remove(&id);
        }
    }

    /// The ids of every running tunnel, oldest first.
    pub fn all_running_ids(&self) -> Vec<String> {
        let running = |t: &&Tunnel| self.children.contains_key(&t.id);
        self.tunnels.iter().filter(running).map(|t| t.id.clone()).collect()
    }

    fn running_ids(&self, project: &str) -> Vec<String> {
        let owned = |t: &&Tunnel| t.project == project && self.children.contains_key(&t.id);
        self.tunnels.iter().filter(owned).map(|t| t.id.clone()).collect()
    }
}

/// Whether a step is setup, and its command.
fn split(step: Step) -> (bool, Command) {
    match step {
        Step::Setup(command) => (true, command),
        Step::Host(command) => (false, command),
    }
}

impl Running {
    /// Spawns the first step of `launch`.
    fn launch(
        mut launch: Box<dyn Launch>,
        now_ms: u64,
        spawn: impl FnOnce(&Command) -> Result<Box<dyn TunnelProcess>, Error>,
    ) -> Result<Self, Error> {
        let (setup, command) = split(launch.next(None).map_err(Error::Invalid)?);
        let process = spawn(&command)?;
        Ok(Self {
            process,
            launch,
            setup,
            step_started_ms: now_ms,
            setup_stdout: String::new(),
            stdout_partial: String::new(),
            stderr_partial: String::new(),
        })
    }

    /// Polls the child and moves the tunnel along; whether a child still runs. A TLS origin
    /// is only reported for a tunnel that still runs: one that ended keeps its https target
    /// for a Retry.
    fn tick(
        &mut self,
        tunnel: &mut Tunnel,
        now_ms: u64,
        spawn: impl FnOnce(&Command) -> Result<Box<dyn TunnelProcess>, Error>,
        changes: &mut Vec<Change>,
    ) -> bool {
        let ended = match self.process.poll() {
            Ok(chunk) => {
                let seen = self.ingest(tunnel, &chunk);
                if seen.live {
                    changes.push(Change::Live { id: tunnel.id.clone() });
                }
                let ended = match (seen.failure, chunk.status) {
                    (Some(message), _) => {
                        self.process.kill();
                        Some(tunnel.on_output_failure(message))
                    }
                    (None, Some(0)) if self.setup => self.next_step(tunnel, now_ms, spawn, changes),
                    (None, Some(code)) => Some(tunnel.on_exit(code)),
                    (None, None) => self.overdue(tunnel, now_ms),
                };
                if seen.tls_origin && ended.is_none() {
                    changes.push(Change::TlsOrigin { id: tunnel.id.clone() });
                }
                ended
            }
            Err(error) => Some(tunnel.on_poll_error(&error.to_string())),
        };
        if ended == Some(true) {
            changes.push(Change::Failed { id: tunnel.id.clone() });
        }
        ended.is_none()
    }

    /// After a setup step exited 0: spawns the next step. `Some(failed)` when it could not.
    fn next_step(
        &mut self,
        tunnel: &mut Tunnel,
        now_ms: u64,
        spawn: impl FnOnce(&Command) -> Result<Box<dyn TunnelProcess>, Error>,
        changes: &mut Vec<Change>,
    ) -> Option<bool> {
        let program = provider(tunnel.provider).program();
        let stdout = std::mem::take(&mut self.setup_stdout);
        let next = self.launch.next(Some(&stdout)).map_err(|reason| Failure::new(reason, &[])).and_then(|step| {
            let (setup, command) = split(step);
            self.process = spawn(&command).map_err(|error| classify(&error, program))?;
            (self.setup, self.step_started_ms) = (setup, now_ms);
            Ok(())
        });
        if tunnel.devtunnel_id.is_none()
            && let Some(remote) = self.launch.remote_id()
        {
            tunnel.devtunnel_id = Some(remote.to_string());
            changes.push(Change::Created { id: tunnel.id.clone() });
        }
        next.err().map(|failure| tunnel.on_step_error(failure))
    }

    /// Kills a step past its deadline: `Some(failed)` when it did.
    fn overdue(&mut self, tunnel: &mut Tunnel, now_ms: u64) -> Option<bool> {
        let elapsed = now_ms.saturating_sub(self.step_started_ms);
        let failed = match self.setup {
            true => (elapsed >= SETUP_TIMEOUT_MS).then(|| tunnel.on_setup_timeout()),
            false => (tunnel.status == Status::Starting && elapsed >= URL_TIMEOUT_MS).then(|| tunnel.on_timeout()),
        }?;
        self.process.kill();
        Some(failed)
    }

    /// Records the chunk's lines in the tunnel; whether one of them made it live and the first
    /// failure the provider read in them. Only the host step's output of a starting tunnel
    /// can carry either.
    fn ingest(&mut self, tunnel: &mut Tunnel, chunk: &Chunk) -> Seen {
        if self.setup {
            push_capped(&mut self.setup_stdout, &chunk.stdout, MAX_SETUP_STDOUT);
        }
        let exited = chunk.status.is_some();
        let stdout = take_lines(&mut self.stdout_partial, &chunk.stdout, exited);
        let stderr = take_lines(&mut self.stderr_partial, &chunk.stderr, exited);
        let provider = provider(tunnel.provider);
        let url_stream = (!self.setup).then(|| provider.url_stream());
        let mut seen = Seen::default();
        for (stream, lines) in [(Stream::Stdout, stdout), (Stream::Stderr, stderr)] {
            for line in lines {
                tunnel.push_output(&line);
                if self.setup {
                    continue;
                }
                if tunnel.status == Status::Starting && seen.failure.is_none() {
                    seen.failure = provider.output_failure(&line, tunnel.visibility);
                }
                if Some(stream) == url_stream && seen.failure.is_none() {
                    let url = provider.parse_url(&line);
                    seen.live |= url.is_some_and(|url| tunnel.on_url(&url));
                }
                seen.tls_origin |= switch_to_https(tunnel, provider, &line);
            }
        }
        seen
    }
}

/// What a chunk's lines told about the tunnel.
#[derive(Default)]
struct Seen {
    live: bool,
    failure: Option<String>,
    /// The tunnel's local origin turned out to speak TLS: its target is now https.
    tls_origin: bool,
}

/// Switches a local http tunnel to https when `line` says its origin speaks TLS; whether it
/// did. Once https, later such lines change nothing.
fn switch_to_https(tunnel: &mut Tunnel, provider: &dyn Provider, line: &str) -> bool {
    let switch = tunnel.target.scheme == Scheme::Http && tunnel.target.is_local() && provider.tls_origin(line);
    if switch {
        tunnel.target.scheme = Scheme::Https;
    }
    switch
}

/// Appends as much of `s` to `buf` as fits in `cap` bytes, on a char boundary.
fn push_capped(buf: &mut String, s: &str, cap: usize) {
    let mut end = cap.saturating_sub(buf.len()).min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    buf.push_str(&s[..end]);
}

/// An unfinished line longer than this comes out as a line anyway.
const MAX_PARTIAL_BYTES: usize = 8 * 1024;

/// The complete lines of `partial + new`; the unfinished tail stays in `partial`
/// (or comes out as a line when `flush` is set or it exceeds `MAX_PARTIAL_BYTES`).
fn take_lines(partial: &mut String, new: &str, flush: bool) -> Vec<String> {
    partial.push_str(new);
    let mut lines: Vec<String> = Vec::new();
    let mut start = 0;
    while let Some(end) = partial[start..].find('\n') {
        lines.push(partial[start..start + end].trim_end_matches('\r').to_string());
        start += end + 1;
    }
    partial.drain(..start);
    if (flush || partial.len() > MAX_PARTIAL_BYTES) && !partial.is_empty() {
        lines.push(std::mem::take(partial).trim_end_matches('\r').to_string());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloudflare::Cloudflare;
    use crate::devtunnel::{Existing, Setup};
    use crate::failure::Fix;
    use crate::target::parse;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    const URL_LINE: &str = "2026-12-17T10:00:01Z INF |  https://quiet-river-1234.trycloudflare.com  |";
    const URL: &str = "https://quiet-river-1234.trycloudflare.com";

    struct Fake {
        script: VecDeque<Result<Chunk, Error>>,
        killed: Rc<Cell<bool>>,
        polls: Rc<Cell<u32>>,
    }

    impl TunnelProcess for Fake {
        fn poll(&mut self) -> Result<Chunk, Error> {
            self.polls.set(self.polls.get() + 1);
            self.script.pop_front().unwrap_or_else(|| Ok(Chunk::default()))
        }

        fn kill(&mut self) {
            self.killed.set(true);
        }
    }

    struct Handles {
        killed: Rc<Cell<bool>>,
        polls: Rc<Cell<u32>>,
    }

    fn chunk(stdout: &str, stderr: &str, status: Option<i32>) -> Result<Chunk, Error> {
        Ok(Chunk { stdout: stdout.into(), stderr: stderr.into(), status })
    }

    fn fake(script: Vec<Result<Chunk, Error>>) -> (Box<dyn TunnelProcess>, Handles) {
        let killed = Rc::new(Cell::new(false));
        let polls = Rc::new(Cell::new(0));
        let process = Fake { script: script.into(), killed: killed.clone(), polls: polls.clone() };
        (Box::new(process), Handles { killed, polls })
    }

    fn new_tunnel(project: &str, target: &str, provider: ProviderId, visibility: Visibility) -> NewTunnel {
        let target = parse(target).unwrap();
        NewTunnel { project: project.into(), target, provider, visibility, keep_url: false, from_window: true }
    }

    fn cloudflare(project: &str, target: &str) -> NewTunnel {
        new_tunnel(project, target, ProviderId::Cloudflare, Visibility::Public)
    }

    fn cf_launch() -> Box<dyn Launch> {
        Cloudflare.launch(&parse("3000").unwrap())
    }

    fn start_in(sup: &mut Supervisor, project: &str, script: Vec<Result<Chunk, Error>>, now: u64) -> (String, Handles) {
        let (process, handles) = fake(script);
        let id = sup.start(cloudflare(project, "3000"), cf_launch(), now, |_| Ok(process)).unwrap();
        (id, handles)
    }

    fn start_one(script: Vec<Result<Chunk, Error>>) -> (Supervisor, String, Handles) {
        let mut sup = Supervisor::default();
        let (id, handles) = start_in(&mut sup, "/p", script, 0);
        (sup, id, handles)
    }

    fn status(sup: &Supervisor, id: &str) -> Status {
        sup.tunnel(id).unwrap().status
    }

    #[test]
    fn start_records_a_starting_tunnel_with_sequential_ids() {
        let mut sup = Supervisor::default();
        let (a, _) = start_in(&mut sup, "/p", vec![], 5);
        let (b, _) = start_in(&mut sup, "/p", vec![], 6);
        assert_eq!((a.as_str(), b.as_str()), ("t1", "t2"));
        let t = sup.tunnel("t1").unwrap();
        assert_eq!(
            (t.status, t.project.as_str(), t.visibility, t.keep_url),
            (Status::Starting, "/p", Visibility::Public, false)
        );
        assert_eq!((t.devtunnel_id.as_deref(), sup.children["t1"].step_started_ms), (None, 5));
        assert_eq!(sup.running_count(), 2);
        assert!(!sup.running_ids("/p").is_empty());
        assert!(sup.running_ids("/other").is_empty());
    }

    #[test]
    fn spawn_gets_the_provider_command() {
        let mut sup = Supervisor::default();
        let seen = RefCell::new(None);
        let (process, _) = fake(vec![]);
        sup.start(cloudflare("/p", "5173"), Cloudflare.launch(&parse("5173").unwrap()), 0, |command| {
            *seen.borrow_mut() = Some(command.clone());
            Ok(process)
        })
        .unwrap();
        let command = seen.into_inner().unwrap();
        assert_eq!(command.program, "cloudflared");
        assert_eq!(command.args, ["tunnel", "--no-autoupdate", "--url", "http://localhost:5173"]);
    }

    #[test]
    fn spawn_error_records_nothing() {
        let mut sup = Supervisor::default();
        let result =
            sup.start(cloudflare("/p", "3000"), cf_launch(), 0, |_| Err(Error::Denied("process:cloudflared".into())));
        assert_eq!(result, Err(Error::Denied("process:cloudflared".into())));
        assert_eq!(sup.tunnels_of("/p").count(), 0);
        let (id, _) = start_in(&mut sup, "/p", vec![], 0);
        assert_eq!(id, "t1");
    }

    #[test]
    fn ninth_start_is_refused_without_spawning() {
        let mut sup = Supervisor::default();
        for _ in 0..MAX_RUNNING {
            start_in(&mut sup, "/p", vec![], 0);
        }
        let spawned = Cell::new(false);
        let result = sup.start(cloudflare("/q", "3000"), cf_launch(), 0, |_| {
            spawned.set(true);
            Ok(fake(vec![]).0)
        });
        assert_eq!(result, Err(Error::Invalid(messages::TOO_MANY.into())));
        assert!(!spawned.get());
        assert_eq!(sup.running_count(), MAX_RUNNING);
    }

    #[test]
    fn url_split_across_polls_goes_live_once() {
        let (head, tail) = URL_LINE.split_at(40);
        let script = vec![
            chunk("", head, None),
            chunk("", &format!("{tail}\n"), None),
            chunk("", &format!("{URL_LINE}\n"), None),
        ];
        let (mut sup, id, _) = start_one(script);
        assert_eq!(sup.tick("/p", 1), vec![]);
        assert_eq!(status(&sup, &id), Status::Starting);
        assert_eq!(sup.tick("/p", 2), vec![Change::Live { id: id.clone() }]);
        assert_eq!(sup.tunnel(&id).unwrap().url.as_deref(), Some(URL));
        assert_eq!(sup.tick("/p", 3), vec![]);
        assert_eq!(status(&sup, &id), Status::Live);
    }

    #[test]
    fn url_on_the_wrong_stream_is_ignored() {
        let (mut sup, id, _) = start_one(vec![chunk(&format!("{URL_LINE}\n"), "", None)]);
        assert_eq!(sup.tick("/p", 1), vec![]);
        assert_eq!(status(&sup, &id), Status::Starting);
        assert_eq!(sup.tunnel(&id).unwrap().output, [URL_LINE]);
    }

    #[test]
    fn output_keeps_both_streams_and_handles_crlf() {
        let (mut sup, id, _) = start_one(vec![chunk("out 1\r\nout 2\n", "err 1\n", None)]);
        sup.tick("/p", 1);
        assert_eq!(sup.tunnel(&id).unwrap().output, ["out 1", "out 2", "err 1"]);
    }

    #[test]
    fn exit_before_url_fails_with_the_last_line() {
        let (mut sup, id, handles) = start_one(vec![chunk("", "ERR port in use\n", Some(1))]);
        assert_eq!(sup.tick("/p", 1), vec![Change::Failed { id: id.clone() }]);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!(t.status, Status::Failed);
        assert_eq!(t.error.as_deref(), Some("cloudflared exited with code 1: ERR port in use"));
        assert_eq!(sup.running_count(), 0);
        assert!(!handles.killed.get());
        assert_eq!(sup.tick("/p", 2), vec![]);
        assert_eq!(handles.polls.get(), 1);
    }

    #[test]
    fn exit_flushes_the_unfinished_tail() {
        let (mut sup, id, _) = start_one(vec![chunk("", "bye", Some(3))]);
        sup.tick("/p", 1);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!(t.output, ["bye"]);
        assert_eq!(t.error.as_deref(), Some("cloudflared exited with code 3: bye"));
    }

    #[test]
    fn exit_after_live_fails_even_with_code_zero() {
        let script = vec![chunk("", &format!("{URL_LINE}\n"), None), chunk("", "", Some(0))];
        let (mut sup, id, _) = start_one(script);
        sup.tick("/p", 1);
        assert_eq!(sup.tick("/p", 2), vec![Change::Failed { id: id.clone() }]);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!((t.status, t.url.clone()), (Status::Failed, None));
        assert!(t.error.as_deref().unwrap().starts_with("cloudflared exited with code 0"));
    }

    #[test]
    fn url_and_exit_in_one_chunk_report_both_changes() {
        let (mut sup, id, _) = start_one(vec![chunk("", &format!("{URL_LINE}\n"), Some(1))]);
        let changes = sup.tick("/p", 1);
        assert_eq!(changes, vec![Change::Live { id: id.clone() }, Change::Failed { id }]);
    }

    #[test]
    fn poll_error_fails_the_tunnel() {
        let (mut sup, id, _) = start_one(vec![Err(Error::Failed("gone".into()))]);
        assert_eq!(sup.tick("/p", 1), vec![Change::Failed { id: id.clone() }]);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!(t.status, Status::Failed);
        assert!(t.error.as_deref().unwrap().starts_with("cloudflared stopped: "));
        assert!(t.error.as_deref().unwrap().contains("gone"));
        assert_eq!(sup.running_count(), 0);
    }

    #[test]
    fn no_url_in_thirty_seconds_kills_and_fails() {
        let (mut sup, id, handles) = start_one(vec![]);
        assert_eq!(sup.tick("/p", URL_TIMEOUT_MS - 1), vec![]);
        assert_eq!(status(&sup, &id), Status::Starting);
        assert!(!handles.killed.get());
        assert_eq!(sup.tick("/p", URL_TIMEOUT_MS), vec![Change::Failed { id: id.clone() }]);
        assert!(handles.killed.get());
        let t = sup.tunnel(&id).unwrap();
        assert_eq!(t.error.as_deref(), Some("cloudflared printed no URL within 30 seconds."));
        assert_eq!(sup.running_count(), 0);
    }

    #[test]
    fn live_tunnels_do_not_time_out() {
        let (mut sup, id, handles) = start_one(vec![chunk("", &format!("{URL_LINE}\n"), None)]);
        sup.tick("/p", 1);
        assert_eq!(sup.tick("/p", URL_TIMEOUT_MS * 10), vec![]);
        assert_eq!(status(&sup, &id), Status::Live);
        assert!(!handles.killed.get());
    }

    #[test]
    fn timeout_counts_from_the_start_time() {
        let mut sup = Supervisor::default();
        let (id, _) = start_in(&mut sup, "/p", vec![], 100_000);
        assert_eq!(sup.tick("/p", 100_000 + URL_TIMEOUT_MS - 1), vec![]);
        assert_eq!(sup.tick("/p", 100_000 + URL_TIMEOUT_MS), vec![Change::Failed { id }]);
    }

    #[test]
    fn stop_kills_and_marks_stopped() {
        let (mut sup, id, handles) = start_one(vec![]);
        assert!(sup.stop(&id));
        assert!(handles.killed.get());
        assert_eq!(status(&sup, &id), Status::Stopped);
        assert_eq!(sup.running_count(), 0);
        assert!(!sup.stop(&id));
        assert!(!sup.stop("nope"));
        assert_eq!(sup.tick("/p", 1), vec![]);
    }

    #[test]
    fn tick_tunnel_polls_only_that_tunnel() {
        let mut sup = Supervisor::default();
        let (a, ha) = start_in(&mut sup, "/p", vec![chunk("", "", Some(1))], 0);
        let (b, hb) = start_in(&mut sup, "/p", vec![chunk("", "", Some(1))], 0);
        assert_eq!(sup.tick_tunnel(&a, 1, |_| unreachable!()), vec![Change::Failed { id: a.clone() }]);
        assert_eq!((ha.polls.get(), hb.polls.get()), (1, 0));
        assert!(!sup.is_running(&a));
        assert!(sup.is_running(&b));
        assert_eq!(sup.tick_tunnel("nope", 1, |_| unreachable!()), vec![]);
        assert_eq!(sup.all_running_ids(), [b]);
    }

    #[test]
    fn is_full_at_the_limit() {
        let mut sup = Supervisor::default();
        for _ in 0..MAX_RUNNING - 1 {
            start_in(&mut sup, "/p", vec![], 0);
        }
        assert!(!sup.is_full());
        start_in(&mut sup, "/q", vec![], 0);
        assert!(sup.is_full());
        assert_eq!(sup.all_running_ids().len(), MAX_RUNNING);
    }

    #[test]
    fn stop_project_only_stops_that_project() {
        let mut sup = Supervisor::default();
        let (a, ha) = start_in(&mut sup, "/a", vec![], 0);
        let (a2, _) = start_in(&mut sup, "/a", vec![], 0);
        let (b, hb) = start_in(&mut sup, "/b", vec![], 0);
        assert_eq!(sup.stop_project("/a").len(), 2);
        assert!(ha.killed.get());
        assert!(!hb.killed.get());
        assert_eq!(
            (status(&sup, &a), status(&sup, &a2), status(&sup, &b)),
            (Status::Stopped, Status::Stopped, Status::Starting)
        );
        assert!(sup.stop_project("/a").is_empty());
    }

    #[test]
    fn tick_only_polls_the_given_project() {
        let mut sup = Supervisor::default();
        let (_, ha) = start_in(&mut sup, "/a", vec![], 0);
        let (_, hb) = start_in(&mut sup, "/b", vec![], 0);
        sup.tick("/a", 1);
        assert_eq!((ha.polls.get(), hb.polls.get()), (1, 0));
    }

    #[test]
    fn retry_restarts_in_place() {
        let mut sup = Supervisor::default();
        let (first, _) = start_in(&mut sup, "/p", vec![chunk("", "boom\n", Some(1))], 0);
        let (second, _) = start_in(&mut sup, "/p", vec![], 0);
        sup.tick_tunnel(&first, 1, |_| panic!("unexpected spawn"));
        sup.tunnels.iter_mut().find(|t| t.id == first).unwrap().name = "api".into();
        let (process, _) = fake(vec![]);
        assert_eq!(sup.retry(&first, cf_launch(), 9, |_| Ok(process)), Ok(first.clone()));
        let ids: Vec<_> = sup.tunnels_of("/p").map(|t| t.id.as_str()).collect();
        assert_eq!(ids, [first.as_str(), second.as_str()]);
        let t = sup.tunnel(&first).unwrap();
        assert_eq!((t.status, t.target.port, t.name.as_str()), (Status::Starting, 3000, "api"));
        assert_eq!((t.url.clone(), t.error.clone(), t.output.clone()), (None, None, vec!["boom".to_string()]));
        assert_eq!(sup.children[&first].step_started_ms, 9);
        assert!(sup.is_running(&first));
        assert_eq!(sup.running_count(), 2);
    }

    #[test]
    fn retry_failure_changes_nothing() {
        let (mut sup, id, _) = start_one(vec![]);
        sup.stop(&id);
        let result = sup.retry(&id, cf_launch(), 1, |_| Err(Error::Failed("no".into())));
        assert_eq!(result, Err(Error::Failed("no".into())));
        assert_eq!(status(&sup, &id), Status::Stopped);
        assert!(!sup.is_running(&id));
    }

    #[test]
    fn retry_at_the_limit_is_refused_without_spawning() {
        let mut sup = Supervisor::default();
        let (id, _) = start_in(&mut sup, "/p", vec![], 0);
        sup.stop(&id);
        for _ in 0..MAX_RUNNING {
            start_in(&mut sup, "/q", vec![], 0);
        }
        let result = sup.retry(&id, cf_launch(), 1, |_| panic!("must not spawn"));
        assert_eq!(result, Err(Error::Invalid(messages::TOO_MANY.into())));
    }

    #[test]
    fn restart_starts_the_new_target_in_place() {
        let (mut sup, id, old) = start_one(vec![chunk("", &format!("INF |  {URL}  |\n"), None)]);
        sup.tick("/p", 0);
        let edit = Edit { target: Some("4000".into()), ..Edit::default() };
        assert_eq!(sup.edit(&id, &edit), Ok(true));
        sup.stop(&id);
        let (process, new) = fake(vec![]);
        let seen = RefCell::new(Vec::new());
        let spawn = |c: &Command| {
            seen.borrow_mut().extend(c.args.clone());
            Ok(process)
        };
        let launch = Cloudflare.launch(&parse("4000").unwrap());
        assert_eq!(sup.restart(&id, Ok(launch), 7, spawn, |e| Failure::new(e.to_string(), &[])), Ok(id.clone()));
        assert!(old.killed.get() && !new.killed.get());
        assert_eq!(seen.borrow()[3], "http://localhost:4000");
        let tunnel = sup.tunnel(&id).unwrap();
        assert_eq!((tunnel.status, tunnel.url.clone()), (Status::Starting, None));
        assert_eq!(sup.children[&id].step_started_ms, 7);
        assert!(sup.is_running(&id));
    }

    #[test]
    fn restart_that_cannot_spawn_ends_failed_with_the_reason_and_fixes() {
        let (mut sup, id, _) = start_one(vec![]);
        sup.stop(&id);
        let spawn = |_: &Command| Err(Error::Failed("no such file".into()));
        let failure = |e: &Error| Failure::new(format!("cannot start: {e}"), &[Fix::Install]);
        let restarted = sup.restart(&id, Ok(cf_launch()), 0, spawn, failure);
        assert!(restarted.is_err());
        let tunnel = sup.tunnel(&id).unwrap();
        assert_eq!(tunnel.status, Status::Failed);
        assert_eq!(tunnel.reason().as_deref(), Some("cannot start: no such file"));
        assert_eq!(tunnel.fixes, [Fix::Install]);
        assert!(!sup.is_running(&id));
    }

    #[test]
    fn restart_without_a_launch_ends_failed_without_spawning() {
        let (mut sup, id, _) = start_one(vec![]);
        sup.stop(&id);
        let spawn = |_: &Command| -> Result<Box<dyn TunnelProcess>, Error> { panic!("unexpected spawn") };
        let failure = |e: &Error| Failure::new(e.to_string(), &[]);
        let restarted = sup.restart(&id, Err(Error::Invalid("no port".into())), 0, spawn, failure);
        assert!(restarted.is_err());
        assert_eq!(status(&sup, &id), Status::Failed);
        assert!(!sup.is_running(&id));
    }

    #[test]
    fn edit_reports_whether_a_restart_is_needed() {
        let (mut sup, id, _) = start_one(vec![]);
        let name = Edit { name: Some("web".into()), ..Edit::default() };
        assert_eq!(sup.edit(&id, &name), Ok(false));
        let bad = Edit { target: Some("abc".into()), ..Edit::default() };
        assert_eq!(sup.edit(&id, &bad), Err(messages::INVALID_TARGET.into()));
        assert_eq!(sup.edit("t9", &name), Ok(false));
        sup.stop(&id);
        let target = Edit { target: Some("4000".into()), ..Edit::default() };
        assert_eq!(sup.edit(&id, &target), Ok(false), "a stopped tunnel just changes");
    }

    #[test]
    fn retry_refuses_unknown_and_active_tunnels() {
        let (mut sup, id, _) = start_one(vec![]);
        assert_eq!(sup.retry("nope", cf_launch(), 0, |_| Ok(fake(vec![]).0)), Err(Error::NotFound("nope".into())));
        let active = sup.retry(&id, cf_launch(), 0, |_| Ok(fake(vec![]).0));
        assert_eq!(active, Err(Error::Invalid(messages::NOT_RETRYABLE.into())));
    }

    #[test]
    fn remove_kills_a_running_child_and_forgets_the_tunnel() {
        let (mut sup, id, handles) = start_one(vec![]);
        assert!(sup.remove(&id));
        assert!(handles.killed.get());
        assert!(sup.tunnel(&id).is_none());
        assert_eq!(sup.running_count(), 0);
        assert!(!sup.remove(&id));
    }

    #[test]
    fn remove_drops_a_finished_tunnel() {
        let (mut sup, id, handles) = start_one(vec![]);
        sup.stop(&id);
        assert!(sup.remove(&id));
        assert!(sup.tunnel(&id).is_none());
        assert!(handles.killed.get());
    }

    #[test]
    fn counts_and_listing_are_per_project() {
        let mut sup = Supervisor::default();
        let (live, _) = start_in(&mut sup, "/p", vec![chunk("", &format!("{URL_LINE}\n"), None)], 0);
        let (stopped, _) = start_in(&mut sup, "/p", vec![], 0);
        start_in(&mut sup, "/p", vec![], 0);
        start_in(&mut sup, "/q", vec![], 0);
        sup.tick_tunnel(&live, 1, |_| panic!("unexpected spawn"));
        sup.stop(&stopped);
        assert_eq!(sup.live_count("/p"), 1);
        assert_eq!(sup.live_count("/q"), 0);
        assert_eq!(sup.live_count("/none"), 0);
        assert_eq!(sup.tunnels_of("/p").count(), 3);
    }

    #[test]
    fn new_tunnels_get_name_and_visibility() {
        let (sup, id, _) = start_one(vec![]);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!((t.name.as_str(), t.visibility), ("localhost:3000", Visibility::Public));
    }

    fn restored(target: &str) -> Restored {
        Restored {
            name: "web".into(),
            target: parse(target).unwrap(),
            provider: ProviderId::DevTunnels,
            visibility: Visibility::Tenant,
            keep_url: true,
            auto_start: true,
            devtunnel_id: Some("abcd.euw".into()),
            https_port: None,
        }
    }

    #[test]
    fn restore_adds_a_stopped_tunnel_with_the_saved_config() {
        let mut sup = Supervisor::default();
        let (first, _) = start_in(&mut sup, "/p", vec![], 0);
        let id = sup.restore("/p", restored("3001"));
        assert_eq!((first.as_str(), id.as_str()), ("t1", "t2"));
        let t = sup.tunnel(&id).unwrap();
        assert_eq!((t.status, t.name.as_str(), t.project.as_str()), (Status::Stopped, "web", "/p"));
        assert_eq!((t.visibility, t.keep_url, t.auto_start, t.from_window), (Visibility::Tenant, true, true, false));
        assert_eq!((t.devtunnel_id.as_deref(), t.url.as_deref(), t.target.port), (Some("abcd.euw"), None, 3001));
        assert!(!sup.is_running(&id));
        assert_eq!(sup.running_count(), 1);
    }

    #[test]
    fn remove_project_forgets_only_that_projects_tunnels_and_kills_children() {
        let mut sup = Supervisor::default();
        let (running, handles) = start_in(&mut sup, "/p", vec![], 0);
        let restored_id = sup.restore("/p", restored("3001"));
        let (other, other_handles) = start_in(&mut sup, "/q", vec![], 0);
        sup.remove_project("/p");
        assert!(handles.killed.get() && !other_handles.killed.get());
        assert!(sup.tunnel(&running).is_none() && sup.tunnel(&restored_id).is_none());
        assert_eq!(status(&sup, &other), Status::Starting);
        assert_eq!(sup.running_count(), 1);
        sup.remove_project("/none");
    }

    #[test]
    fn finished_tunnels_are_all_kept() {
        let mut sup = Supervisor::default();
        for _ in 0..30 {
            let (id, _) = start_in(&mut sup, "/p", vec![], 0);
            sup.stop(&id);
        }
        start_in(&mut sup, "/p", vec![], 0);
        assert_eq!(sup.tunnels_of("/p").filter(|t| t.status == Status::Stopped).count(), 30);
    }

    // Multi-step launches, driven by the real Dev Tunnels setup.

    const CREATE: &str = include_str!("../tests/fixtures/devtunnel-create.json");
    const DT_URL_LINE: &str =
        "Connect via browser: https://abcd1234.euw.devtunnels.ms:5173, https://abcd1234-5173.euw.devtunnels.ms";
    const DT_URL: &str = "https://abcd1234-5173.euw.devtunnels.ms";

    /// Hands out scripted children in order and records the commands it was given.
    #[derive(Default)]
    struct Spawner {
        children: RefCell<VecDeque<(Box<dyn TunnelProcess>, Handles)>>,
        handles: RefCell<Vec<Handles>>,
        commands: RefCell<Vec<String>>,
        error: RefCell<Option<Error>>,
    }

    impl Spawner {
        fn new(scripts: Vec<Vec<Result<Chunk, Error>>>) -> Self {
            let spawner = Self::default();
            spawner.children.borrow_mut().extend(scripts.into_iter().map(fake));
            spawner
        }

        fn spawn(&self, command: &Command) -> Result<Box<dyn TunnelProcess>, Error> {
            assert_eq!(command.program, "devtunnel");
            self.commands.borrow_mut().push(command.args.join(" "));
            if let Some(error) = self.error.borrow_mut().take() {
                return Err(error);
            }
            let (process, handles) = self.children.borrow_mut().pop_front().expect("a scripted child");
            self.handles.borrow_mut().push(handles);
            Ok(process)
        }

        fn commands(&self) -> Vec<String> {
            self.commands.borrow().clone()
        }

        fn killed(&self, step: usize) -> bool {
            self.handles.borrow()[step].killed.get()
        }
    }

    fn start_devtunnel(
        sup: &mut Supervisor,
        visibility: Visibility,
        existing: Option<Existing>,
        sp: &Spawner,
    ) -> String {
        let new = new_tunnel("/p", "5173", ProviderId::DevTunnels, visibility);
        let launch = Box::new(Setup::new(new.target.clone(), visibility, existing));
        sup.start(new, launch, 0, |c| sp.spawn(c)).unwrap()
    }

    fn tick_dt(sup: &mut Supervisor, id: &str, now: u64, sp: &Spawner) -> Vec<Change> {
        sup.tick_tunnel(id, now, |c| sp.spawn(c))
    }

    fn created(id: &str) -> Change {
        Change::Created { id: id.into() }
    }

    #[test]
    fn three_steps_go_live_and_report_the_created_tunnel_once() {
        let (head, tail) = CREATE.split_at(CREATE.len() / 2);
        let sp = Spawner::new(vec![
            vec![chunk(head, "", None), chunk(tail, "", Some(0))],
            vec![chunk("Port 5173 added.\n", "", Some(0))],
            vec![chunk("Hosting port: 5173\n", "", None), chunk(&format!("{DT_URL_LINE}\n"), "", None)],
        ]);
        let mut sup = Supervisor::default();
        let id = start_devtunnel(&mut sup, Visibility::Private, None, &sp);
        assert_eq!(sup.tunnel(&id).unwrap().devtunnel_id, None);
        assert_eq!(tick_dt(&mut sup, &id, 1, &sp), vec![]);
        assert_eq!(tick_dt(&mut sup, &id, 2, &sp), vec![created(&id)]);
        assert_eq!(sup.tunnel(&id).unwrap().devtunnel_id.as_deref(), Some("abcd1234.euw"));
        assert_eq!(tick_dt(&mut sup, &id, 3, &sp), vec![]);
        assert_eq!(tick_dt(&mut sup, &id, 4, &sp), vec![]);
        assert_eq!(tick_dt(&mut sup, &id, 5, &sp), vec![Change::Live { id: id.clone() }]);
        assert_eq!(
            sp.commands(),
            [
                "create --json --nologo",
                "port create abcd1234.euw -p 5173 --protocol http --nologo",
                "host abcd1234.euw --nologo"
            ]
        );
        let t = sup.tunnel(&id).unwrap();
        assert_eq!((t.status, t.url.as_deref()), (Status::Live, Some(DT_URL)));
        assert!(t.output.iter().any(|l| l == "Port 5173 added."));
        assert_eq!(sup.running_count(), 1);
    }

    #[test]
    fn existing_tunnel_is_known_from_the_start_and_not_reported_as_created() {
        let sp = Spawner::new(vec![vec![chunk(&format!("{DT_URL_LINE}\n"), "", None)]]);
        let mut sup = Supervisor::default();
        let existing = Some(Existing { id: "abcd1234.euw".into(), visibility: Some(Visibility::Private) });
        let id = start_devtunnel(&mut sup, Visibility::Private, existing, &sp);
        assert_eq!(sup.tunnel(&id).unwrap().devtunnel_id.as_deref(), Some("abcd1234.euw"));
        assert_eq!(tick_dt(&mut sup, &id, 1, &sp), vec![Change::Live { id }]);
        assert_eq!(sp.commands(), ["host abcd1234.euw --nologo"]);
    }

    #[test]
    fn setup_step_failing_fails_the_tunnel() {
        let sp = Spawner::new(vec![vec![chunk("", "Login token expired.\n", Some(1))]]);
        let mut sup = Supervisor::default();
        let id = start_devtunnel(&mut sup, Visibility::Private, None, &sp);
        assert_eq!(tick_dt(&mut sup, &id, 1, &sp), vec![Change::Failed { id: id.clone() }]);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!(t.error.as_deref(), Some("devtunnel exited with code 1: Login token expired."));
        assert_eq!((sp.commands().len(), sup.running_count()), (1, 0));
    }

    #[test]
    fn setup_step_running_too_long_is_killed() {
        let sp = Spawner::new(vec![vec![]]);
        let mut sup = Supervisor::default();
        let id = start_devtunnel(&mut sup, Visibility::Private, None, &sp);
        assert_eq!(tick_dt(&mut sup, &id, SETUP_TIMEOUT_MS - 1, &sp), vec![]);
        assert!(!sp.killed(0));
        assert_eq!(tick_dt(&mut sup, &id, SETUP_TIMEOUT_MS, &sp), vec![Change::Failed { id: id.clone() }]);
        assert!(sp.killed(0));
        let error = sup.tunnel(&id).unwrap().error.clone();
        assert_eq!(error.as_deref(), Some("devtunnel did not finish setting up the tunnel within 30 seconds."));
        assert_eq!(sup.running_count(), 0);
    }

    #[test]
    fn url_timeout_counts_from_the_host_step() {
        let sp = Spawner::new(vec![
            vec![chunk(CREATE, "", Some(0))],
            vec![chunk("", "", None), chunk("", "", Some(0))],
            vec![],
        ]);
        let mut sup = Supervisor::default();
        let id = start_devtunnel(&mut sup, Visibility::Private, None, &sp);
        tick_dt(&mut sup, &id, 20_000, &sp);
        tick_dt(&mut sup, &id, 25_000, &sp);
        tick_dt(&mut sup, &id, 40_000, &sp);
        assert_eq!(sp.commands().len(), 3);
        assert_eq!(tick_dt(&mut sup, &id, 40_000 + URL_TIMEOUT_MS - 1, &sp), vec![]);
        assert_eq!(tick_dt(&mut sup, &id, 40_000 + URL_TIMEOUT_MS, &sp), vec![Change::Failed { id: id.clone() }]);
        assert!(sp.killed(2));
        let error = sup.tunnel(&id).unwrap().error.clone();
        assert_eq!(error.as_deref(), Some("devtunnel printed no URL within 30 seconds."));
    }

    #[test]
    fn spawn_failure_mid_sequence_fails_after_reporting_the_created_tunnel() {
        let sp = Spawner::new(vec![vec![chunk(CREATE, "", Some(0))]]);
        let mut sup = Supervisor::default();
        let id = start_devtunnel(&mut sup, Visibility::Private, None, &sp);
        *sp.error.borrow_mut() = Some(Error::Denied("process:devtunnel".into()));
        assert_eq!(tick_dt(&mut sup, &id, 1, &sp), vec![created(&id), Change::Failed { id: id.clone() }]);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!(t.error, Some(messages::not_allowed("devtunnel")));
        assert_eq!(t.fixes, [crate::failure::Fix::OpenPermissions]);
        assert_eq!(t.devtunnel_id.as_deref(), Some("abcd1234.euw"));
        assert_eq!((sp.commands().len(), sup.running_count()), (2, 0));
    }

    #[test]
    fn launch_error_fails_the_tunnel() {
        let sp = Spawner::new(vec![vec![chunk("{}", "", Some(0))]]);
        let mut sup = Supervisor::default();
        let id = start_devtunnel(&mut sup, Visibility::Private, None, &sp);
        assert_eq!(tick_dt(&mut sup, &id, 1, &sp), vec![Change::Failed { id: id.clone() }]);
        assert_eq!(sup.tunnel(&id).unwrap().error.as_deref(), Some(messages::NO_TUNNEL_ID));
        assert_eq!((sp.commands().len(), sup.running_count()), (1, 0));
    }

    #[test]
    fn url_in_setup_output_is_ignored() {
        let stdout = format!("{DT_URL_LINE}\n{CREATE}");
        let sp = Spawner::new(vec![vec![chunk(&stdout, "", None), chunk("", "", Some(0))], vec![]]);
        let mut sup = Supervisor::default();
        let id = start_devtunnel(&mut sup, Visibility::Private, None, &sp);
        assert_eq!(tick_dt(&mut sup, &id, 1, &sp), vec![]);
        assert_eq!(tick_dt(&mut sup, &id, 2, &sp), vec![created(&id)]);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!((t.status, t.url.as_deref()), (Status::Starting, None));
        assert_eq!(t.output[0], DT_URL_LINE);
    }

    #[test]
    fn retry_keeps_the_visibility_and_takes_a_fresh_launch() {
        let sp = Spawner::new(vec![vec![chunk("", "", Some(1))], vec![]]);
        let mut sup = Supervisor::default();
        let new = NewTunnel { keep_url: true, ..new_tunnel("/p", "5173", ProviderId::DevTunnels, Visibility::Tenant) };
        let launch = Box::new(Setup::new(new.target.clone(), Visibility::Tenant, None));
        let id = sup.start(new, launch, 0, |c| sp.spawn(c)).unwrap();
        tick_dt(&mut sup, &id, 1, &sp);
        let existing = Some(Existing { id: "x.euw".into(), visibility: Some(Visibility::Tenant) });
        let launch = Box::new(Setup::new(parse("5173").unwrap(), Visibility::Tenant, existing));
        let new_id = sup.retry(&id, launch, 2, |c| sp.spawn(c)).unwrap();
        let t = sup.tunnel(&new_id).unwrap();
        assert_eq!((t.visibility, t.keep_url, t.devtunnel_id.as_deref()), (Visibility::Tenant, true, Some("x.euw")));
        assert_eq!(sp.commands().last().map(String::as_str), Some("host x.euw --nologo"));
    }

    #[test]
    fn push_capped_stops_at_the_cap_on_a_char_boundary() {
        let mut buf = String::from("ab");
        push_capped(&mut buf, "cdé", 4);
        assert_eq!(buf, "abcd");
        let mut buf = String::from("ab");
        push_capped(&mut buf, "éf", 3);
        assert_eq!(buf, "ab");
        push_capped(&mut buf, "x", 3);
        push_capped(&mut buf, "y", 3);
        assert_eq!(buf, "abx");
    }

    // Output lines are reconstructed from the tailscale source, not recorded.
    const ENABLE_LINK: &str = "https://login.tailscale.com/f/funnel?node=nABC123CNTRL";
    const NOT_RUNNING: &str =
        "Failed to connect to local Tailscale daemon for /var/run/tailscale/tailscaled.sock; not running?";

    fn start_ts(
        sup: &mut Supervisor,
        project: &str,
        v: Visibility,
        port: u16,
        script: Vec<Result<Chunk, Error>>,
    ) -> (String, Handles) {
        let (process, handles) = fake(script);
        let target = parse("3000").unwrap();
        let launch = Box::new(crate::tailscale::Serve::new(&target, v, port));
        let new = new_tunnel(project, "3000", ProviderId::Tailscale, v);
        (sup.start(new, launch, 0, |_| Ok(process)).unwrap(), handles)
    }

    #[test]
    fn enable_link_on_stdout_fails_a_starting_tunnel_and_kills() {
        let mut sup = Supervisor::default();
        let (id, h) =
            start_ts(&mut sup, "/p", Visibility::Public, 443, vec![chunk(&format!("{ENABLE_LINK}\n"), "", None)]);
        let changes = sup.tick("/p", 1);
        assert_eq!(changes, [Change::Failed { id: id.clone() }]);
        let t = sup.tunnel(&id).unwrap();
        let message = format!("Enable Funnel in the Tailscale admin console, then retry: {ENABLE_LINK}");
        assert_eq!((t.status, t.error.as_deref()), (Status::Failed, Some(message.as_str())));
        assert!(h.killed.get());
        assert!(!sup.is_running(&id));
    }

    #[test]
    fn output_failure_beats_a_zero_exit_in_the_same_chunk() {
        let mut sup = Supervisor::default();
        let (id, _) = start_ts(
            &mut sup,
            "/p",
            Visibility::Public,
            443,
            vec![chunk(&format!("{ENABLE_LINK}\nafter\n"), "", Some(0))],
        );
        sup.tick("/p", 1);
        let t = sup.tunnel(&id).unwrap();
        assert!(t.error.as_deref().unwrap().starts_with("Enable Funnel"));
        assert_eq!(t.run_output().last().map(String::as_str), Some("after"));
    }

    #[test]
    fn not_running_on_stderr_then_exit_maps_the_message() {
        let mut sup = Supervisor::default();
        let script = vec![chunk("", &format!("{NOT_RUNNING}\n"), None), chunk("", "", Some(1))];
        let (id, _) = start_ts(&mut sup, "/p", Visibility::Tailnet, 443, script);
        assert_eq!(sup.tick("/p", 1), [Change::Failed { id: id.clone() }]);
        assert_eq!(sup.tunnel(&id).unwrap().error.as_deref(), Some(crate::messages::TAILSCALE_NOT_RUNNING));
    }

    #[test]
    fn the_first_output_failure_wins() {
        let mut sup = Supervisor::default();
        let text = format!("{NOT_RUNNING}\n{ENABLE_LINK}\n");
        let (id, _) = start_ts(&mut sup, "/p", Visibility::Public, 443, vec![chunk(&text, "", None)]);
        sup.tick("/p", 1);
        assert_eq!(sup.tunnel(&id).unwrap().error.as_deref(), Some(crate::messages::TAILSCALE_NOT_RUNNING));
    }

    #[test]
    fn a_live_tunnel_ignores_failure_looking_lines() {
        let mut sup = Supervisor::default();
        let script = vec![
            chunk("https://mac.tail1234.ts.net/\n", "", None),
            chunk(&format!("{NOT_RUNNING}\n{ENABLE_LINK}\n"), "", None),
        ];
        let (id, h) = start_ts(&mut sup, "/p", Visibility::Tailnet, 443, script);
        assert_eq!(sup.tick("/p", 1), [Change::Live { id: id.clone() }]);
        assert!(sup.tick("/p", 2).is_empty());
        assert_eq!(status(&sup, &id), Status::Live);
        assert!(!h.killed.get());
    }

    #[test]
    fn other_providers_ignore_failure_looking_lines() {
        let (mut sup, id, _) = start_one(vec![chunk(&format!("{ENABLE_LINK}\n"), "", None)]);
        assert!(sup.tick("/p", 1).is_empty());
        assert_eq!(status(&sup, &id), Status::Starting);
    }

    const TLS_ORIGIN: &str = include_str!("../tests/fixtures/cloudflared-tls-origin.stderr");

    /// Starts a Cloudflare tunnel of `target` that prints `script`.
    fn start_target(target: &str, script: Vec<Result<Chunk, Error>>) -> (Supervisor, String, Handles) {
        let mut sup = Supervisor::default();
        let (process, handles) = fake(script);
        let id = sup.start(cloudflare("/p", target), cf_launch(), 0, |_| Ok(process)).unwrap();
        (sup, id, handles)
    }

    #[test]
    fn a_tls_origin_switches_a_local_http_tunnel_to_https_once() {
        let (head, tail) = TLS_ORIGIN.split_at(60);
        let script = vec![
            chunk("", &format!("{URL_LINE}\n{TLS_ORIGIN}{head}"), None),
            chunk("", tail, None),
            chunk("", TLS_ORIGIN, None),
        ];
        let (mut sup, id, h) = start_target("3000", script);
        assert_eq!(sup.tick("/p", 1), [Change::Live { id: id.clone() }, Change::TlsOrigin { id: id.clone() }]);
        assert_eq!(sup.tunnel(&id).unwrap().target.origin(), "https://localhost:3000");
        assert!(sup.tick("/p", 2).is_empty());
        assert!(sup.tick("/p", 3).is_empty());
        // Restarting is the caller's: the tunnel still runs.
        assert_eq!(status(&sup, &id), Status::Live);
        assert!(!h.killed.get());
    }

    #[test]
    fn a_tls_origin_in_the_chunk_that_ends_the_tunnel_only_fails_it() {
        let stderr = format!("{URL_LINE}\n{TLS_ORIGIN}");
        let (mut sup, id, _) = start_target("3000", vec![chunk("", &stderr, Some(1))]);
        assert_eq!(sup.tick("/p", 1), [Change::Live { id: id.clone() }, Change::Failed { id: id.clone() }]);
        assert_eq!(status(&sup, &id), Status::Failed);
        // Retry starts it over https.
        assert_eq!(sup.tunnel(&id).unwrap().target.origin(), "https://localhost:3000");
    }

    #[test]
    fn use_https_switches_the_target_and_ignores_unknown_tunnels() {
        let mut sup = Supervisor::default();
        let id = sup.restore("/p", restored("http://localhost:3001"));
        sup.use_https(&id);
        let t = sup.tunnel(&id).unwrap();
        assert_eq!((t.target.origin(), t.status), ("https://localhost:3001".into(), Status::Stopped));
        sup.use_https("t9");
    }

    #[test]
    fn a_tls_origin_of_a_remote_or_https_target_changes_nothing() {
        for (target, origin) in [
            ("http://example.com:8080", "http://example.com:8080"),
            ("https://localhost:3000", "https://localhost:3000"),
        ] {
            let (mut sup, id, _) = start_target(target, vec![chunk("", TLS_ORIGIN, None)]);
            let changes = sup.tick("/p", 1);
            assert!(!changes.contains(&Change::TlsOrigin { id: id.clone() }), "{target}");
            assert_eq!(sup.tunnel(&id).unwrap().target.origin(), origin);
        }
    }

    #[test]
    fn tailscale_ports_in_use_counts_active_tailscale_tunnels_only() {
        let mut sup = Supervisor::default();
        start_in(&mut sup, "/a", vec![], 0);
        start_ts(&mut sup, "/a", Visibility::Public, 443, vec![]);
        let (stopped, _) = start_ts(&mut sup, "/b", Visibility::Public, 8443, vec![]);
        let (failed, _) = start_ts(&mut sup, "/b", Visibility::Tailnet, 8444, vec![chunk("", "", Some(1))]);
        start_ts(&mut sup, "/b", Visibility::Tailnet, 10000, vec![]);
        sup.stop(&stopped);
        sup.tick_tunnel(&failed, 1, |_| panic!("unexpected spawn"));
        assert_eq!(status(&sup, &failed), Status::Failed);
        assert_eq!(sup.tailscale_ports_in_use(), [443, 10000]);
    }

    #[test]
    fn retry_takes_the_port_of_the_new_launch() {
        let mut sup = Supervisor::default();
        let (id, _) = start_ts(&mut sup, "/p", Visibility::Public, 443, vec![chunk("", "", Some(1))]);
        sup.tick("/p", 1);
        let target = parse("3000").unwrap();
        let (process, _) = fake(vec![]);
        let launch = Box::new(crate::tailscale::Serve::new(&target, Visibility::Public, 8443));
        sup.retry(&id, launch, 2, |_| Ok(process)).unwrap();
        assert_eq!(sup.tunnel(&id).unwrap().https_port, Some(8443));
    }

    #[test]
    fn take_lines_splits_many_lines_at_once() {
        let mut partial = String::from("0");
        let text: String = (1..=1000).map(|i| format!("{i}\r\n")).collect::<String>() + "tail";
        let lines = take_lines(&mut partial, &text, false);
        assert_eq!(lines.len(), 1000);
        assert_eq!((lines[0].as_str(), lines[1].as_str(), lines[999].as_str()), ("01", "2", "1000"));
        assert_eq!(partial, "tail");
    }

    #[test]
    fn take_lines_caps_the_partial_tail() {
        let mut partial = String::new();
        let long = "x".repeat(MAX_PARTIAL_BYTES);
        assert!(take_lines(&mut partial, &long, false).is_empty());
        assert_eq!(partial.len(), MAX_PARTIAL_BYTES);
        let lines = take_lines(&mut partial, "y", false);
        assert_eq!(lines, [format!("{long}y")]);
        assert!(partial.is_empty());
    }

    #[test]
    fn take_lines_keeps_the_partial_tail() {
        let mut partial = String::new();
        assert_eq!(take_lines(&mut partial, "a\nb", false), ["a"]);
        assert_eq!(take_lines(&mut partial, "c\n\nd", false), ["bc", ""]);
        assert_eq!(take_lines(&mut partial, "", true), ["d"]);
        assert_eq!(partial, "");
    }
}
