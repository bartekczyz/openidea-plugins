//! Deletes the Dev Tunnels tunnels that are not kept: `devtunnel delete` runs as a child
//! polled by the `devtunnel:delete` timer.

use crate::devtunnel;
use crate::host_child::HostChild;
use crate::store;
use crate::supervisor::TunnelProcess;
use crate::{POLL_MS, TunnelPlugin};
use openidea_plugin::{Project, host};

pub const DELETE_TIMER: &str = "devtunnel:delete";
/// How long one deletion may run before it is killed.
const DELETE_TIMEOUT_MS: u64 = 60_000;
/// `devtunnel delete` exits with this when the tunnel is already gone.
const NOT_FOUND: i32 = 2;

struct Deletion {
    /// The tunnel's record key.
    key: String,
    process: Box<dyn TunnelProcess>,
    started_ms: u64,
}

#[derive(Default)]
pub struct Deletions {
    pending: Vec<Deletion>,
}

impl Deletions {
    pub fn add(&mut self, key: String, process: Box<dyn TunnelProcess>, now_ms: u64) {
        self.pending.push(Deletion { key, process, started_ms: now_ms });
    }

    pub fn contains(&self, key: &str) -> bool {
        self.pending.iter().any(|d| d.key == key)
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Polls every deletion; returns the record keys of the tunnels now gone. A deletion that
    /// failed or ran past its deadline is dropped and its record kept, for the next activation.
    pub fn tick(&mut self, now_ms: u64) -> Vec<String> {
        let mut gone = Vec::new();
        self.pending.retain_mut(|d| match d.process.poll().map(|chunk| chunk.status) {
            Ok(Some(0 | NOT_FOUND)) => {
                gone.push(d.key.clone());
                false
            }
            Ok(None) if now_ms.saturating_sub(d.started_ms) < DELETE_TIMEOUT_MS => true,
            Ok(None) => {
                d.process.kill();
                false
            }
            Ok(Some(_)) | Err(_) => false,
        });
        gone
    }
}

impl TunnelPlugin {
    /// Deletes the Dev Tunnels tunnel of an ended tunnel that is not kept (a kept one that never
    /// went live is not). `project` is the tunnel's project when it is still open.
    pub(crate) fn delete_remote(&mut self, id: &str, project: Option<&Project>) {
        let Some(t) = self.supervisor.tunnel(id) else { return };
        let Some(remote) = t.devtunnel_id.as_deref().filter(|remote| !store::kept(&t.project, remote)) else {
            return;
        };
        let key = store::key(&t.project, remote);
        self.start_deletion(key, project);
    }

    /// Deletes every project's tunnels that are not kept: left over when the IDE quit while they ran.
    pub(crate) fn delete_leftovers(&mut self) {
        for key in store::leftovers() {
            self.start_deletion(key, None);
        }
    }

    /// Starts deleting the tunnel of record `key`. When `devtunnel` can't start, the record
    /// stays for the next activation.
    fn start_deletion(&mut self, key: String, project: Option<&Project>) {
        let Some(remote) = store::id_of(&key) else { return };
        if self.deletions.contains(&key) {
            return;
        }
        let Ok(child) = host::start(&devtunnel::delete(remote), project) else { return };
        let mut process = Box::new(HostChild(child));
        if host::schedule(DELETE_TIMER, POLL_MS).is_err() {
            // Nothing would poll it.
            process.kill();
            return;
        }
        self.deletions.add(key, process, (self.clock)());
    }

    /// Polls the deletions, forgets the deleted tunnels and keeps polling while any runs.
    pub(crate) fn poll_deletions(&mut self) {
        if self.deletions.is_empty() {
            return;
        }
        for key in self.deletions.tick((self.clock)()) {
            store::remove(&key);
        }
        if !self.deletions.is_empty() {
            let _ = host::schedule(DELETE_TIMER, POLL_MS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devtunnel::{Existing, Setup};
    use crate::provider::ProviderId;
    use crate::supervisor::NewTunnel;
    use crate::target;
    use crate::tunnel::Visibility;
    use openidea_plugin::Error;
    use openidea_plugin::host::{Chunk, storage};
    use openidea_plugin::mock::MockHost;
    use std::cell::Cell;
    use std::rc::Rc;

    struct Fake {
        status: Result<Option<i32>, ()>,
        killed: Rc<Cell<bool>>,
    }

    impl TunnelProcess for Fake {
        fn poll(&mut self) -> Result<Chunk, Error> {
            let status = self.status.map_err(|()| Error::Failed("gone".into()))?;
            Ok(Chunk { status, ..Chunk::default() })
        }

        fn kill(&mut self) {
            self.killed.set(true);
        }
    }

    fn add(d: &mut Deletions, key: &str, status: Result<Option<i32>, ()>, now: u64) -> Rc<Cell<bool>> {
        let killed = Rc::new(Cell::new(false));
        d.add(key.into(), Box::new(Fake { status, killed: killed.clone() }), now);
        killed
    }

    #[test]
    fn deleted_and_not_found_tunnels_are_gone() {
        let mut d = Deletions::default();
        add(&mut d, "a", Ok(Some(0)), 0);
        add(&mut d, "b", Ok(Some(2)), 0);
        assert!(d.contains("a"));
        assert_eq!(d.tick(1), ["a", "b"]);
        assert!(d.is_empty());
    }

    #[test]
    fn failed_deletions_keep_their_record() {
        let mut d = Deletions::default();
        add(&mut d, "a", Ok(Some(1)), 0);
        add(&mut d, "b", Err(()), 0);
        assert!(d.tick(1).is_empty());
        assert!(d.is_empty());
    }

    #[test]
    fn running_deletions_are_killed_after_a_minute() {
        let mut d = Deletions::default();
        let killed = add(&mut d, "a", Ok(None), 1_000);
        assert!(d.tick(1_000 + DELETE_TIMEOUT_MS - 1).is_empty());
        assert!(d.contains("a") && !killed.get());
        assert!(d.tick(1_000 + DELETE_TIMEOUT_MS).is_empty());
        assert!(d.is_empty() && killed.get());
    }

    const ROOT: &str = "/project";

    /// A plugin with the tunnel records `records` of `ROOT`: (id, value).
    fn plugin_with(records: &[(&str, &str)]) -> (MockHost, TunnelPlugin) {
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events", "process:devtunnel"]);
        for (id, value) in records {
            storage::set(&store::key(ROOT, id), value).unwrap();
        }
        (host, TunnelPlugin::with_clock(|| 0))
    }

    /// Starts hosting the kept tunnel `remote` again.
    fn host_kept(plugin: &mut TunnelPlugin, remote: &str) -> String {
        let target = target::parse("3000").unwrap();
        let existing = Some(Existing { id: remote.into(), visibility: Some(Visibility::Private) });
        let launch = Box::new(Setup::new(target.clone(), Visibility::Private, existing));
        let new = NewTunnel {
            project: ROOT.into(),
            target,
            provider: ProviderId::DevTunnels,
            visibility: Visibility::Private,
            keep_url: true,
            from_window: false,
        };
        let process = || -> Box<dyn TunnelProcess> { Box::new(Fake { status: Ok(None), killed: Rc::default() }) };
        plugin.supervisor.start(new, launch, 0, |_| Ok(process())).unwrap()
    }

    #[test]
    fn a_kept_tunnel_is_deleted_when_it_ends_unless_it_went_live() {
        for (value, deleted) in [
            ("private\t1\t1\thttp://localhost:3000", false),
            ("unknown\t1\t1\thttp://localhost:3000", false),
            ("private\t1\t0\thttp://localhost:3000", true),
        ] {
            let (host, mut plugin) = plugin_with(&[("x.euw", value)]);
            let id = host_kept(&mut plugin, "x.euw");
            assert!(plugin.stop_one(&id, None));
            assert_eq!(plugin.deletions.contains(&store::key(ROOT, "x.euw")), deleted, "{value:?}");
            assert_eq!(host.timers().contains_key(DELETE_TIMER), deleted, "{value:?}");
        }
    }

    #[test]
    fn leftovers_include_kept_tunnels_that_never_went_live() {
        let (_host, mut plugin) = plugin_with(&[
            ("live.euw", "tenant\t1\t1\thttp://localhost:3000"),
            ("setup.euw", "unknown\t1\t0\thttp://localhost:3000"),
            ("new.euw", "public\t0\t1\thttp://localhost:3000"),
        ]);
        plugin.delete_leftovers();
        let deleting = |id| plugin.deletions.contains(&store::key(ROOT, id));
        assert!(!deleting("live.euw"));
        assert!(deleting("setup.euw") && deleting("new.euw"));
    }
}
