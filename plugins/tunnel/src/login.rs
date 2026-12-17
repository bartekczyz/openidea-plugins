//! Signing in to Dev Tunnels: `devtunnel user login` opens the browser and runs as a child
//! polled by the `devtunnel:login` timer, then the action that waited for it runs.

use crate::devtunnel::{self, is_signed_in};
use crate::failure::{self, classify};
use crate::host_child::HostChild;
use crate::provider::{ProviderId, provider};
use crate::supervisor::{NewTunnel, TunnelProcess};
use crate::{POLL_MS, TunnelPlugin, messages, notify, picks, project_for, report_failure, send};
use openidea_plugin::{Error, Invocation, Project, host};

pub const LOGIN_TIMER: &str = "devtunnel:login";
/// How long the user has to finish signing in.
const LOGIN_TIMEOUT_MS: u64 = 5 * 60_000;

/// How starting a tunnel went.
pub enum Begin {
    Started,
    /// It starts once the user signed in.
    SigningIn,
    /// Nothing started, and the user was told why.
    NotStarted,
    /// The start failed.
    Failed(Error),
    /// The sign-in it needs was refused (busy, dismissed or not possible here).
    Refused(Error),
}

/// What runs once signed in.
pub enum Pending {
    Nothing,
    Start(NewTunnel),
    /// Retry this tunnel.
    Retry(String),
}

pub struct SignIn {
    process: Box<dyn TunnelProcess>,
    started_ms: u64,
    /// The project to tell about a failure.
    root: String,
    pending: Pending,
    last_line: Option<String>,
}

pub enum Tick {
    Running(Box<SignIn>),
    Done { root: String, pending: Pending },
    Failed { root: String, message: String },
}

impl SignIn {
    pub fn new(process: Box<dyn TunnelProcess>, root: String, pending: Pending, now_ms: u64) -> Self {
        Self { process, started_ms: now_ms, root, pending, last_line: None }
    }

    pub fn tick(mut self: Box<Self>, now_ms: u64) -> Tick {
        let chunk = match self.process.poll() {
            Ok(chunk) => chunk,
            Err(error) => return self.failed(messages::poll_failed(devtunnel::PROGRAM, &error.to_string())),
        };
        let mut lines = [&chunk.stdout, &chunk.stderr].into_iter().flat_map(|s| s.lines()).map(str::trim);
        if let Some(line) = lines.rfind(|l| !l.is_empty()) {
            self.last_line = Some(line.to_string());
        }
        match chunk.status {
            Some(0) => Tick::Done { root: self.root, pending: self.pending },
            Some(code) => {
                let message = messages::exited(devtunnel::PROGRAM, code, self.last_line.as_deref());
                self.failed(message)
            }
            None if now_ms.saturating_sub(self.started_ms) >= LOGIN_TIMEOUT_MS => {
                self.process.kill();
                self.failed(messages::SIGN_IN_TIMEOUT.into())
            }
            None => Tick::Running(self),
        }
    }

    fn failed(self, message: String) -> Tick {
        Tick::Failed { root: self.root, message }
    }
}

/// Whether `devtunnel user show` reports a signed-in user. Any exit but 0 is signed out.
fn signed_in(project: &Project) -> Result<bool, Error> {
    let out = host::run_command(&devtunnel::user_show(), Some(project), None)?;
    Ok(out.status == Some(0) && is_signed_in(&out.stdout))
}

impl TunnelPlugin {
    /// Starts a tunnel; a Dev Tunnels one signs in first when needed.
    pub(crate) fn begin(&mut self, ctx: &Invocation, project: &Project, new: NewTunnel) -> Begin {
        if new.provider == ProviderId::DevTunnels {
            match signed_in(project) {
                Ok(true) => {}
                Ok(false) => {
                    return match self.sign_in(ctx, project, Pending::Start(new)) {
                        Ok(true) => Begin::SigningIn,
                        Ok(false) => Begin::NotStarted,
                        Err(error) => Begin::Refused(error),
                    };
                }
                Err(error) => {
                    self.note_availability(ProviderId::DevTunnels, Some(&error));
                    return Begin::Failed(error);
                }
            }
        }
        match self.start_tunnel(ctx, project, new) {
            Ok(_) => Begin::Started,
            Err(error) => Begin::Failed(error),
        }
    }

    /// The `sign-in` command: `arg` is a tunnel to retry afterwards.
    pub(crate) fn sign_in_command(&mut self, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        let project = ctx.project().ok_or_else(|| Error::Invalid(messages::NO_PROJECT.into()))?;
        let pending = arg.filter(|id| !id.is_empty()).map_or(Pending::Nothing, |id| Pending::Retry(id.into()));
        self.sign_in(ctx, &project, pending)?;
        Ok(None)
    }

    /// Asks how to sign in and starts `devtunnel user login`; `pending` runs when it succeeds.
    /// Whether the login started. A sign-in that ended unseen (its window closed, which drops
    /// its timer and kills it) is settled first; one still running refuses.
    fn sign_in(&mut self, ctx: &Invocation, project: &Project, pending: Pending) -> Result<bool, Error> {
        if self.poll_sign_in(ctx) {
            return Err(Error::Invalid(messages::SIGN_IN_BUSY.into()));
        }
        let root = project.root()?;
        let github = picks::sign_in_with_github()?;
        let child = match host::start(&devtunnel::login(github), Some(project)) {
            Ok(child) => child,
            Err(error) => {
                let failure = classify(&error, devtunnel::PROGRAM);
                let devtunnels = provider(ProviderId::DevTunnels);
                send(project, &notify::sign_in_failed(&failure.message, &failure.fixes, devtunnels));
                return Ok(false);
            }
        };
        let mut process = Box::new(HostChild(child));
        if let Err(error) = host::schedule(LOGIN_TIMER, POLL_MS) {
            // Nothing would poll it.
            process.kill();
            return Err(error);
        }
        self.signing_in = Some(Box::new(SignIn::new(process, root, pending, (self.clock)())));
        Ok(true)
    }

    /// Polls the sign-in: once it ended, what waited for it runs (or the failure is told).
    /// Whether it still runs.
    pub(crate) fn poll_sign_in(&mut self, ctx: &Invocation) -> bool {
        let Some(sign_in) = self.signing_in.take() else { return false };
        match sign_in.tick((self.clock)()) {
            Tick::Running(sign_in) => {
                self.signing_in = Some(sign_in);
                let _ = host::schedule(LOGIN_TIMER, POLL_MS);
                return true;
            }
            Tick::Done { root, pending } => self.after_sign_in(ctx, &root, pending),
            Tick::Failed { root, message } => {
                if let Some(project) = project_for(&root, ctx) {
                    send(&project, &notify::sign_in_failed(&message, &[], provider(ProviderId::DevTunnels)));
                }
            }
        }
        false
    }

    /// Runs what waited for the sign-in; what can't run is told to the project that signed in
    /// (or the window's).
    fn after_sign_in(&mut self, ctx: &Invocation, root: &str, pending: Pending) {
        let devtunnels = provider(ProviderId::DevTunnels);
        let told = project_for(root, ctx).or_else(|| ctx.project());
        match pending {
            Pending::Start(new) => match project_for(&new.project, ctx) {
                Some(project) => {
                    let (label, id) = (new.target.label(), new.provider);
                    if let Err(error) = self.start_tunnel(ctx, &project, new) {
                        report_failure(Some(&project), &label, &error, None, id);
                    }
                }
                None => {
                    let message = notify::failed(&new.target.label(), messages::PROJECT_CLOSED, None, &[], devtunnels);
                    told.inspect(|p| send(p, &message));
                }
            },
            Pending::Retry(id) => {
                let label = self.supervisor.tunnel(&id).map_or_else(|| id.clone(), |t| t.target.label());
                if let Err(error) = self.retry(ctx, &id) {
                    let message = notify::failed(&label, &failure::text(&error), None, &[], devtunnels);
                    told.inspect(|p| send(p, &message));
                }
            }
            Pending::Nothing => {
                told.inspect(|p| send(p, &notify::signed_in()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::host::Chunk;
    use openidea_plugin::mock::MockHost;
    use std::cell::Cell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    struct Fake {
        script: VecDeque<Result<Chunk, Error>>,
        killed: Rc<Cell<bool>>,
    }

    impl TunnelProcess for Fake {
        fn poll(&mut self) -> Result<Chunk, Error> {
            self.script.pop_front().unwrap_or_else(|| Ok(Chunk::default()))
        }

        fn kill(&mut self) {
            self.killed.set(true);
        }
    }

    fn chunk(stdout: &str, stderr: &str, status: Option<i32>) -> Result<Chunk, Error> {
        Ok(Chunk { stdout: stdout.into(), stderr: stderr.into(), status })
    }

    fn sign_in(script: Vec<Result<Chunk, Error>>, pending: Pending) -> (Box<SignIn>, Rc<Cell<bool>>) {
        let killed = Rc::new(Cell::new(false));
        let process = Box::new(Fake { script: script.into(), killed: killed.clone() });
        (Box::new(SignIn::new(process, "/p".into(), pending, 1_000)), killed)
    }

    fn running(tick: Tick) -> Box<SignIn> {
        match tick {
            Tick::Running(s) => s,
            _ => panic!("expected running"),
        }
    }

    fn failure(tick: Tick) -> (String, String) {
        match tick {
            Tick::Failed { root, message } => (root, message),
            _ => panic!("expected failed"),
        }
    }

    #[test]
    fn exit_zero_hands_back_the_pending_action() {
        let (s, _) = sign_in(vec![chunk("To sign in, use a web browser...\n", "", None), chunk("", "", Some(0))], {
            Pending::Retry("t3".into())
        });
        let s = running(s.tick(2_000));
        match s.tick(3_000) {
            Tick::Done { root, pending: Pending::Retry(id) } => assert_eq!((root.as_str(), id.as_str()), ("/p", "t3")),
            _ => panic!("expected done"),
        }
    }

    #[test]
    fn non_zero_exit_quotes_the_last_line() {
        let script = vec![chunk("Logging in...\n", "", None), chunk("", "Error: login cancelled\n\n", Some(1))];
        let (s, _) = sign_in(script, Pending::Nothing);
        let s = running(s.tick(2_000));
        assert_eq!(
            failure(s.tick(3_000)),
            ("/p".into(), "devtunnel exited with code 1: Error: login cancelled".into())
        );
    }

    #[test]
    fn poll_errors_fail() {
        let (s, _) = sign_in(vec![Err(Error::Failed("closed".into()))], Pending::Nothing);
        assert_eq!(failure(s.tick(2_000)).1, "devtunnel stopped: closed");
    }

    #[test]
    fn times_out_after_five_minutes() {
        let (s, killed) = sign_in(Vec::new(), Pending::Nothing);
        let s = running(s.tick(1_000 + LOGIN_TIMEOUT_MS - 1));
        assert!(!killed.get());
        assert_eq!(failure(s.tick(1_000 + LOGIN_TIMEOUT_MS)).1, messages::SIGN_IN_TIMEOUT);
        assert!(killed.get());
    }

    const ROOT: &str = "/project";

    /// A plugin whose sign-in from `ROOT`, left over from a closed window, polls `script`.
    fn left_over(script: Vec<Result<Chunk, Error>>, pending: Pending) -> (MockHost, TunnelPlugin) {
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events", "process:devtunnel"]);
        let mut plugin = TunnelPlugin::with_clock(|| 0);
        let process = Box::new(Fake { script: script.into(), killed: Rc::default() });
        plugin.signing_in = Some(Box::new(SignIn::new(process, ROOT.into(), pending, 0)));
        (host, plugin)
    }

    fn titles(host: &MockHost) -> Vec<String> {
        host.project_notifications().into_iter().map(|(_, n)| n.notification.title).collect()
    }

    #[test]
    fn a_sign_in_that_ended_unseen_is_told_and_does_not_block_the_next() {
        for ended in [chunk("", "", Some(-1)), Err(Error::Failed("closed".into()))] {
            let (host, mut plugin) = left_over(vec![ended], Pending::Nothing);
            host.answer_next_prompt(Some(&["github"]));
            assert_eq!(plugin.sign_in_command(&host.invocation(), None), Ok(None));
            assert_eq!(titles(&host), [messages::SIGN_IN_FAILED]);
            assert!(plugin.signing_in.is_some());
            assert_eq!(host.timers().get(LOGIN_TIMER), Some(&POLL_MS));
        }
    }

    #[test]
    fn a_sign_in_that_succeeded_unseen_runs_what_waited_first() {
        let (host, mut plugin) = left_over(vec![chunk("", "", Some(0))], Pending::Nothing);
        host.answer_next_prompt(Some(&["github"]));
        assert_eq!(plugin.sign_in_command(&host.invocation(), None), Ok(None));
        assert_eq!(titles(&host), [messages::SIGNED_IN]);
        assert!(plugin.signing_in.is_some());
    }

    #[test]
    fn a_tunnel_that_waited_for_the_sign_in_is_probed_when_it_starts() {
        let target = crate::target::parse("5173").unwrap();
        let (provider, visibility) = (ProviderId::DevTunnels, crate::tunnel::Visibility::Private);
        let new = NewTunnel { project: ROOT.into(), target, provider, visibility, keep_url: false, from_window: true };
        let (host, mut plugin) = left_over(vec![chunk("", "", Some(0))], Pending::Start(new));
        let host = host.with_capabilities(&["project.read", "storage", "events", "process:devtunnel", "net:localhost"]);
        host.on_fetch(|_| Err(Error::Failed("received fatal alert: HandshakeFailure".into())));
        assert!(!plugin.poll_sign_in(&host.invocation()));
        assert_eq!(plugin.supervisor.tunnel("t1").unwrap().target.origin(), "https://localhost:5173");
        assert_eq!(host.requests().len(), 1);
    }

    #[test]
    fn a_sign_in_still_running_refuses_another() {
        let (host, mut plugin) = left_over(Vec::new(), Pending::Nothing);
        let busy = Err(Error::Invalid(messages::SIGN_IN_BUSY.into()));
        assert_eq!(plugin.sign_in_command(&host.invocation(), None), busy);
        assert!(titles(&host).is_empty());
        assert!(plugin.signing_in.is_some());
        assert_eq!(host.timers().get(LOGIN_TIMER), Some(&POLL_MS), "polled again");
    }
}
