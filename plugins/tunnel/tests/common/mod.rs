//! A mock IDE with the plugin installed, shared by the integration tests.
#![allow(dead_code)]

use openidea_plugin::ProcessOutput;
use openidea_plugin::mock::{ActionNotification, MockHost};
use openidea_plugin::views::{ViewEvent, Views};
use openidea_plugin::{Error, Event, Invocation, NotificationLevel, Plugin};
use serde_json::Value;
use std::cell::Cell;
use tunnel::TunnelPlugin;

pub const ROOT: &str = "/project";
pub const VIEW: &str = "tunnels";
pub const CAPABILITIES: [&str; 8] = [
    "project.read",
    "storage",
    "clipboard",
    "events",
    "net:localhost",
    "net:127.0.0.1",
    "process:cloudflared",
    "process:lsof",
];

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(0) };
}

fn fake_clock() -> u64 {
    NOW.with(Cell::get)
}

pub struct Ide {
    pub host: MockHost,
    pub plugin: TunnelPlugin,
}

impl Ide {
    pub fn new() -> Self {
        Self::with_capabilities(&CAPABILITIES)
    }

    pub fn with_capabilities(capabilities: &[&str]) -> Self {
        NOW.with(|now| now.set(0));
        let host = MockHost::install().with_capabilities(capabilities);
        let mut plugin = TunnelPlugin::with_clock(fake_clock);
        plugin.activate(&Default::default()).unwrap();
        Self { host, plugin }
    }

    /// Makes the listening-ports `lsof` print `stdout` and exit with `status`; the lookup
    /// of their processes' folders (`-d cwd`) prints nothing.
    pub fn lsof_prints(&self, stdout: &str, status: i32) {
        let output = ProcessOutput { status: Some(status), stdout: stdout.into(), stderr: String::new() };
        self.host.on_process("lsof", move |args, _| {
            let folders = args.iter().any(|arg| arg == "cwd");
            Ok(if folders { ProcessOutput { stdout: String::new(), ..output.clone() } } else { output.clone() })
        });
    }

    pub fn advance(&self, ms: u64) {
        NOW.with(|now| now.set(now.get() + ms));
    }

    pub fn ctx(&self) -> Invocation<'static> {
        self.host.invocation()
    }

    pub fn run(&mut self, id: &str, arg: Option<&str>) -> Result<Option<String>, Error> {
        let ctx = self.ctx();
        self.plugin.run_command(id, &ctx, arg)
    }

    /// Runs `forward-port`, answering the prompt with `input` and the provider pick with Cloudflare.
    pub fn forward(&mut self, input: &str) -> Result<Option<String>, Error> {
        self.forward_with(&[input, "cloudflare"])
    }

    /// Runs `forward-port`, giving `answers` to its prompt and picks in turn.
    pub fn forward_with(&mut self, answers: &[&str]) -> Result<Option<String>, Error> {
        for answer in answers {
            self.host.answer_next_prompt(Some(&[answer]));
        }
        self.run("forward-port", None)
    }

    /// Loads the plugin again, as after an IDE restart: its storage stays.
    pub fn restart(&mut self) {
        self.plugin = TunnelPlugin::with_clock(fake_clock);
        self.plugin.activate(&Default::default()).unwrap();
    }

    /// Fires the pending timer `id`, as the IDE would, and delivers it.
    pub fn fire(&mut self, id: &str) {
        let event = self.host.fire_timer(id).expect("timer is pending");
        self.deliver(event);
    }

    pub fn deliver(&mut self, event: Event) {
        let ctx = self.ctx();
        self.plugin.handle_events(&[event], &ctx);
    }

    pub fn notifications(&self) -> Vec<ActionNotification> {
        self.host.project_notifications().into_iter().map(|(_, n)| n).collect()
    }

    pub fn errors(&self) -> Vec<ActionNotification> {
        let is_error = |n: &ActionNotification| n.notification.level == NotificationLevel::Error;
        self.notifications().into_iter().filter(is_error).collect()
    }

    /// Sends `json` from the Tunnels page, as `openidea.postMessage` would.
    pub fn send(&mut self, json: &str) -> Result<(), Error> {
        let ctx = self.ctx();
        self.plugin.handle(VIEW, ViewEvent::Message(json.into()), &ctx)
    }

    /// Every message posted to the Tunnels page, parsed.
    pub fn posted(&self) -> Vec<Value> {
        let messages = self.host.view_messages().into_iter().filter(|(view, _)| view == VIEW);
        messages.map(|(_, json)| serde_json::from_str(&json).expect("posted JSON")).collect()
    }

    /// The messages with this `op`, oldest first.
    pub fn posted_op(&self, op: &str) -> Vec<Value> {
        self.posted().into_iter().filter(|m| m["op"] == op).collect()
    }

    /// The last `state` posted to the page.
    pub fn last_state(&self) -> Value {
        self.posted_op("state").pop().expect("a posted state")
    }
}
