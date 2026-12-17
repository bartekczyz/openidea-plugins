//! The supervisor and tunnel model through the crate boundary, with a scripted process.

use openidea_plugin::Error;
use openidea_plugin::host::Chunk;
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use tunnel::messages::{NOT_RETRYABLE, TOO_MANY};
use tunnel::provider::ProviderId;
use tunnel::supervisor::{Change, MAX_RUNNING, Supervisor, TunnelProcess};
use tunnel::target::parse;
use tunnel::tunnel::{OUTPUT_LINES, Status, URL_TIMEOUT_MS};

const URL: &str = "https://quiet-river-1234.trycloudflare.com";

struct Scripted {
    chunks: VecDeque<Chunk>,
    killed: Rc<Cell<bool>>,
}

impl TunnelProcess for Scripted {
    fn poll(&mut self) -> Result<Chunk, Error> {
        Ok(self.chunks.pop_front().unwrap_or_default())
    }

    fn kill(&mut self) {
        self.killed.set(true);
    }
}

fn process(chunks: Vec<Chunk>) -> (Box<dyn TunnelProcess>, Rc<Cell<bool>>) {
    let killed = Rc::new(Cell::new(false));
    (Box::new(Scripted { chunks: chunks.into(), killed: killed.clone() }), killed)
}

fn stderr(text: &str, status: Option<i32>) -> Chunk {
    Chunk { stdout: String::new(), stderr: text.into(), status }
}

fn start(sup: &mut Supervisor, project: &str, chunks: Vec<Chunk>, now: u64) -> (String, Rc<Cell<bool>>) {
    let (p, killed) = process(chunks);
    let id = sup.start(project, parse("5173").unwrap(), ProviderId::Cloudflare, false, now, |_| Ok(p)).unwrap();
    (id, killed)
}

#[test]
fn lifecycle_from_starting_to_live_to_failed() {
    let mut sup = Supervisor::default();
    let chunks = vec![stderr(&format!("INF |  {URL}  |\n"), None), stderr("lost connection\n", Some(1))];
    let (id, _) = start(&mut sup, "/p", chunks, 10);
    let t = sup.tunnel(&id).unwrap();
    assert_eq!((t.status, t.started_at_ms, t.from_window), (Status::Starting, 10, false));
    assert_eq!((t.project.as_str(), t.provider, t.target.port), ("/p", ProviderId::Cloudflare, 5173));
    assert!(t.is_active());

    assert_eq!(sup.tick("/p", 11), vec![Change::Live { id: id.clone() }]);
    assert_eq!(sup.tunnel(&id).unwrap().url.as_deref(), Some(URL));
    assert_eq!(sup.tick("/p", 12), vec![Change::Failed { id: id.clone() }]);
    let t = sup.tunnel(&id).unwrap();
    assert_eq!((t.status, t.url.clone()), (Status::Failed, None));
    assert_eq!(t.error.as_deref(), Some("cloudflared exited with code 1: lost connection"));
    assert_eq!(t.output.len(), 2);
    assert!(!sup.has_running("/p"));
}

#[test]
fn limits_and_timeout() {
    let mut sup = Supervisor::default();
    let (first, killed) = start(&mut sup, "/p", vec![], 0);
    for _ in 1..MAX_RUNNING {
        start(&mut sup, "/q", vec![], 0);
    }
    assert_eq!(sup.running_count(), MAX_RUNNING);
    let refused = sup.start("/q", parse("1").unwrap(), ProviderId::Cloudflare, true, 0, |_| unreachable!());
    assert_eq!(refused, Err(Error::Invalid(TOO_MANY.into())));

    assert_eq!(sup.tick("/p", URL_TIMEOUT_MS), vec![Change::Failed { id: first.clone() }]);
    assert!(killed.get());
    assert_eq!(sup.tunnel(&first).unwrap().status, Status::Failed);
}

#[test]
fn stop_and_retry() {
    let mut sup = Supervisor::default();
    let (a, killed) = start(&mut sup, "/p", vec![], 0);
    let (b, _) = start(&mut sup, "/p", vec![], 0);
    let (c, _) = start(&mut sup, "/other", vec![], 0);
    assert_eq!(sup.retry(&a, 1, |_| unreachable!()), Err(Error::Invalid(NOT_RETRYABLE.into())));
    assert!(sup.stop(&a));
    assert!(killed.get());
    assert_eq!(sup.stop_project("/p"), 1);
    assert_eq!(sup.tunnel(&c).unwrap().status, Status::Starting);
    assert_eq!(sup.tunnels("/p").filter(|t| t.status == Status::Stopped).count(), 2);

    let (p, _) = process(vec![]);
    let again = sup.retry(&b, 5, |_| Ok(p)).unwrap();
    assert!(sup.tunnel(&b).is_none());
    assert_eq!(sup.tunnel(&again).unwrap().started_at_ms, 5);
}

#[test]
fn state_transitions_and_output_cap() {
    let mut sup = Supervisor::default();
    let (id, _) = start(&mut sup, "/p", vec![], 0);
    sup.stop(&id);
    let mut t = sup.tunnels("/p").next().unwrap().clone();
    assert_eq!(t.status, Status::Stopped);
    assert!(!t.on_url(URL) && !t.on_exit(0) && !t.on_poll_error("x") && !t.on_timeout() && !t.stop());

    t.status = Status::Starting;
    assert!(t.on_url(URL));
    assert!(t.on_poll_error("boom"));
    assert_eq!(t.error.as_deref(), Some("cloudflared stopped: boom"));

    t.status = Status::Starting;
    assert!(t.on_timeout());
    t.status = Status::Live;
    assert!(t.on_exit(2));
    t.status = Status::Live;
    assert!(t.stop());

    for i in 0..OUTPUT_LINES + 1 {
        t.push_output(&i.to_string());
    }
    assert_eq!((t.output.len(), t.output[0].as_str()), (OUTPUT_LINES, "1"));
}
