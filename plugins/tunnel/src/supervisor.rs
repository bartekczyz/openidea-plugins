//! Runs tunnels: owns the children, turns their output into state changes.

use crate::cloudflare::Cloudflare;
use crate::messages;
use crate::provider::{ProviderId, Stream, provider};
use crate::target::Target;
use crate::tunnel::{Status, Tunnel, URL_TIMEOUT_MS};
use openidea_plugin::Error;
use openidea_plugin::host::{Chunk, Command};
use std::collections::HashMap;

/// At most this many children run at once (the host's limit per plugin).
pub const MAX_RUNNING: usize = 8;
/// Failed and stopped tunnels kept per project.
const KEPT_TERMINAL: usize = 20;

/// A running program, as far as the supervisor needs it (the host's `Child`, or a fake).
pub trait TunnelProcess {
    fn poll(&mut self) -> Result<Chunk, Error>;
    fn kill(&mut self);
}

/// What the caller must tell the user about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Live { id: String },
    Failed { id: String },
}

struct Running {
    process: Box<dyn TunnelProcess>,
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

    /// Starts a tunnel through `spawn`, which receives the provider's command.
    pub fn start(
        &mut self,
        project: &str,
        target: Target,
        provider_id: ProviderId,
        from_window: bool,
        now_ms: u64,
        spawn: impl FnOnce(&Command) -> Result<Box<dyn TunnelProcess>, Error>,
    ) -> Result<String, Error> {
        if self.is_full() {
            return Err(Error::Invalid(messages::TOO_MANY.into()));
        }
        let provider = provider(provider_id);
        let process = spawn(&host_command(provider_id, &target)?)?;
        self.next_id += 1;
        let id = format!("t{}", self.next_id);
        self.prune(project);
        self.tunnels.push(Tunnel {
            id: id.clone(),
            name: target.label(),
            project: project.to_string(),
            target,
            provider: provider_id,
            visibility: provider.visibility(),
            status: Status::Starting,
            url: None,
            error: None,
            output: Vec::new(),
            run_lines: 0,
            started_at_ms: now_ms,
            from_window,
        });
        self.children
            .insert(id.clone(), Running { process, stdout_partial: String::new(), stderr_partial: String::new() });
        Ok(id)
    }

    /// Starts a stopped or failed tunnel again in place: same id, position and name.
    /// When the spawn fails nothing changes.
    pub fn retry(
        &mut self,
        id: &str,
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
        let process = spawn(&host_command(tunnel.provider, &tunnel.target)?)?;
        if let Some(tunnel) = self.tunnels.iter_mut().find(|t| t.id == id) {
            tunnel.restart(now_ms);
        }
        self.children
            .insert(id.to_string(), Running { process, stdout_partial: String::new(), stderr_partial: String::new() });
        Ok(id.to_string())
    }

    /// Reads the output of one tunnel's child and moves the tunnel along.
    pub fn tick_tunnel(&mut self, id: &str, now_ms: u64) -> Vec<Change> {
        self.tick_one(id, now_ms)
    }

    /// Ticks every running tunnel of a project.
    #[cfg(test)]
    fn tick(&mut self, project: &str, now_ms: u64) -> Vec<Change> {
        let ids = self.running_ids(project);
        ids.iter().flat_map(|id| self.tick_one(id, now_ms)).collect()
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

    /// Forgets a tunnel, killing its child first. Whether it existed.
    pub fn remove(&mut self, id: &str) -> bool {
        if let Some(mut running) = self.children.remove(id) {
            running.process.kill();
        }
        let before = self.tunnels.len();
        self.tunnels.retain(|t| t.id != id);
        self.tunnels.len() != before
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

    /// Drops the oldest finished tunnels of a project beyond `KEPT_TERMINAL`.
    fn prune(&mut self, project: &str) {
        let finished = |t: &Tunnel| t.project == project && !t.is_active();
        let mut excess = self.tunnels.iter().filter(|t| finished(t)).count().saturating_sub(KEPT_TERMINAL);
        self.tunnels.retain(|t| {
            let drop = excess > 0 && finished(t);
            excess -= usize::from(drop);
            !drop
        });
    }

    fn tick_one(&mut self, id: &str, now_ms: u64) -> Vec<Change> {
        let Some(mut running) = self.children.remove(id) else { return Vec::new() };
        let Some(tunnel) = self.tunnels.iter_mut().find(|t| t.id == id) else { return Vec::new() };
        let mut changes = Vec::new();
        let ended = match running.process.poll() {
            Ok(chunk) => {
                if running.ingest(tunnel, &chunk) {
                    changes.push(Change::Live { id: id.to_string() });
                }
                chunk.status.map(|code| tunnel.on_exit(code))
            }
            Err(error) => Some(tunnel.on_poll_error(&error.to_string())),
        };
        match ended {
            Some(failed) => changes.extend(failed.then(|| Change::Failed { id: id.to_string() })),
            None if timed_out(tunnel, now_ms) => {
                running.process.kill();
                changes.extend(tunnel.on_timeout().then(|| Change::Failed { id: id.to_string() }));
            }
            None => {
                self.children.insert(id.to_string(), running);
            }
        }
        changes
    }
}

/// The command that hosts `target`. Dev Tunnels needs setup steps first, so it has none yet.
fn host_command(provider: ProviderId, target: &Target) -> Result<Command, Error> {
    match provider {
        ProviderId::Cloudflare => Ok(Cloudflare.command(target)),
        ProviderId::DevTunnels => Err(Error::Invalid(messages::NOT_AVAILABLE.into())),
    }
}

fn timed_out(tunnel: &Tunnel, now_ms: u64) -> bool {
    tunnel.status == Status::Starting && now_ms.saturating_sub(tunnel.started_at_ms) >= URL_TIMEOUT_MS
}

impl Running {
    /// Records the chunk's lines in the tunnel; whether one of them made it live.
    fn ingest(&mut self, tunnel: &mut Tunnel, chunk: &Chunk) -> bool {
        let exited = chunk.status.is_some();
        let stdout = take_lines(&mut self.stdout_partial, &chunk.stdout, exited);
        let stderr = take_lines(&mut self.stderr_partial, &chunk.stderr, exited);
        let provider = provider(tunnel.provider);
        let mut live = false;
        for (stream, lines) in [(Stream::Stdout, stdout), (Stream::Stderr, stderr)] {
            for line in lines {
                tunnel.push_output(&line);
                if stream == provider.url_stream() {
                    let url = provider.parse_url(&line);
                    live |= url.is_some_and(|url| tunnel.on_url(&url));
                }
            }
        }
        live
    }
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

    fn start_in(sup: &mut Supervisor, project: &str, script: Vec<Result<Chunk, Error>>, now: u64) -> (String, Handles) {
        let (process, handles) = fake(script);
        let id =
            sup.start(project, parse("3000").unwrap(), ProviderId::Cloudflare, true, now, |_| Ok(process)).unwrap();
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
        assert_eq!((t.status, t.started_at_ms, t.project.as_str()), (Status::Starting, 5, "/p"));
        assert_eq!(sup.running_count(), 2);
        assert!(!sup.running_ids("/p").is_empty());
        assert!(sup.running_ids("/other").is_empty());
    }

    #[test]
    fn spawn_gets_the_provider_command() {
        let mut sup = Supervisor::default();
        let seen = RefCell::new(None);
        let (process, _) = fake(vec![]);
        sup.start("/p", parse("5173").unwrap(), ProviderId::Cloudflare, true, 0, |command| {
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
        let result = sup.start("/p", parse("3000").unwrap(), ProviderId::Cloudflare, true, 0, |_| {
            Err(Error::Denied("process:cloudflared".into()))
        });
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
        let result = sup.start("/q", parse("3000").unwrap(), ProviderId::Cloudflare, true, 0, |_| {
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
        assert_eq!(sup.tick_tunnel(&a, 1), vec![Change::Failed { id: a.clone() }]);
        assert_eq!((ha.polls.get(), hb.polls.get()), (1, 0));
        assert!(!sup.is_running(&a));
        assert!(sup.is_running(&b));
        assert_eq!(sup.tick_tunnel("nope", 1), vec![]);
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
        sup.tick_tunnel(&first, 1);
        sup.tunnels.iter_mut().find(|t| t.id == first).unwrap().name = "api".into();
        let (process, _) = fake(vec![]);
        assert_eq!(sup.retry(&first, 9, |_| Ok(process)), Ok(first.clone()));
        let ids: Vec<_> = sup.tunnels_of("/p").map(|t| t.id.as_str()).collect();
        assert_eq!(ids, [first.as_str(), second.as_str()]);
        let t = sup.tunnel(&first).unwrap();
        assert_eq!((t.status, t.started_at_ms, t.target.port, t.name.as_str()), (Status::Starting, 9, 3000, "api"));
        assert_eq!((t.url.clone(), t.error.clone(), t.output.clone()), (None, None, vec!["boom".to_string()]));
        assert!(sup.is_running(&first));
        assert_eq!(sup.running_count(), 2);
    }

    #[test]
    fn retry_failure_changes_nothing() {
        let (mut sup, id, _) = start_one(vec![]);
        sup.stop(&id);
        let result = sup.retry(&id, 1, |_| Err(Error::Failed("no".into())));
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
        let result = sup.retry(&id, 1, |_| panic!("must not spawn"));
        assert_eq!(result, Err(Error::Invalid(messages::TOO_MANY.into())));
    }

    #[test]
    fn retry_refuses_unknown_and_active_tunnels() {
        let (mut sup, id, _) = start_one(vec![]);
        assert_eq!(sup.retry("nope", 0, |_| Ok(fake(vec![]).0)), Err(Error::NotFound("nope".into())));
        assert_eq!(sup.retry(&id, 0, |_| Ok(fake(vec![]).0)), Err(Error::Invalid(messages::NOT_RETRYABLE.into())));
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
        sup.tick_tunnel(&live, 1);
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
        assert_eq!((t.name.as_str(), t.visibility), ("localhost:3000", "Public"));
    }

    #[test]
    fn finished_tunnels_are_pruned_per_project() {
        let mut sup = Supervisor::default();
        let (keep, _) = start_in(&mut sup, "/other", vec![], 0);
        sup.stop(&keep);
        let mut first = String::new();
        for i in 0..KEPT_TERMINAL + 3 {
            let (id, _) = start_in(&mut sup, "/p", vec![], 0);
            sup.stop(&id);
            if i == 0 {
                first = id;
            }
        }
        let (live, _) = start_in(&mut sup, "/p", vec![], 0);
        assert!(sup.tunnel(&first).is_none());
        assert_eq!(sup.tunnels_of("/p").filter(|t| t.status == Status::Stopped).count(), KEPT_TERMINAL);
        assert_eq!(status(&sup, &live), Status::Starting);
        assert_eq!(status(&sup, &keep), Status::Stopped);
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
