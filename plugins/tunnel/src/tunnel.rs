//! One tunnel and how its state changes (pure).

use crate::failure::{Failure, Fix};
use crate::messages;
use crate::provider::{ProviderId, provider};
use crate::target::Target;
use std::iter::Peekable;
use std::str::Chars;

/// How long a starting tunnel may take to print its URL.
pub const URL_TIMEOUT_MS: u64 = 30_000;
/// How long one setup step may run.
pub const SETUP_TIMEOUT_MS: u64 = 30_000;
/// How many output lines a tunnel keeps.
pub const OUTPUT_LINES: usize = 200;

/// Who may open a tunnel's URL. Cloudflare quick tunnels are always `Public`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Private,
    Tenant,
    Public,
    Tailnet,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Tenant => "tenant",
            Self::Public => "public",
            Self::Tailnet => "tailnet",
        }
    }

    /// What the window shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Private => messages::PRIVATE.0,
            Self::Tenant => messages::TENANT.0,
            Self::Public => messages::PUBLIC.0,
            Self::Tailnet => messages::TAILNET.0,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "private" => Some(Self::Private),
            "tenant" => Some(Self::Tenant),
            "public" => Some(Self::Public),
            "tailnet" => Some(Self::Tailnet),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Starting,
    Live,
    Failed,
    Stopped,
}

#[derive(Clone, Debug)]
pub struct Tunnel {
    pub id: String,
    /// What the window shows; starts as the target's label.
    pub name: String,
    /// Root of the project that owns it.
    pub project: String,
    pub target: Target,
    pub provider: ProviderId,
    pub status: Status,
    pub url: Option<String>,
    pub error: Option<String>,
    /// What may fix the failure, when a step could not start.
    pub fixes: Vec<Fix>,
    /// The last `OUTPUT_LINES` lines of both streams: per poll, stdout lines then stderr lines.
    pub output: Vec<String>,
    /// How many lines the current run pushed (at most `OUTPUT_LINES`): the tail of
    /// `output` that belongs to it.
    pub run_lines: usize,
    /// Counts every pushed line, so a poll can tell new output once `output` is capped.
    pub output_seq: u64,
    /// Start when the project opens (stored only for now).
    pub auto_start: bool,
    /// Whether it was started from a window (so a window may show prompts for it).
    pub from_window: bool,
    pub visibility: Visibility,
    /// Keep the provider's tunnel (and so its URL) after it stops.
    pub keep_url: bool,
    /// The Dev Tunnels tunnel id, once known.
    pub devtunnel_id: Option<String>,
    /// The Tailscale HTTPS port the tunnel listens on.
    pub https_port: Option<u16>,
}

impl Tunnel {
    /// Starting or live: a child is expected to be running.
    pub fn is_active(&self) -> bool {
        matches!(self.status, Status::Starting | Status::Live)
    }

    /// Starting -> Live. Ignored in any other state.
    pub fn on_url(&mut self, url: &str) -> bool {
        if self.status != Status::Starting {
            return false;
        }
        self.status = Status::Live;
        self.url = Some(url.to_string());
        true
    }

    /// A tunnel never exits successfully on its own, so any exit is a failure.
    pub fn on_exit(&mut self, code: i32) -> bool {
        let last = self.run_output().iter().rev().map(|l| l.trim()).find(|l| !l.is_empty());
        let last = last.map(shorten);
        let reason = messages::exited(self.program(), code, last.as_deref());
        self.fail(reason)
    }

    /// The child could not be polled any more.
    pub fn on_poll_error(&mut self, error: &str) -> bool {
        let reason = messages::poll_failed(self.program(), error);
        self.fail(reason)
    }

    /// Starting past its URL deadline -> Failed.
    pub fn on_timeout(&mut self) -> bool {
        if self.status != Status::Starting {
            return false;
        }
        let reason = messages::no_url(self.program(), URL_TIMEOUT_MS / 1000);
        self.fail(reason)
    }

    /// A setup step ran past `SETUP_TIMEOUT_MS`.
    pub fn on_setup_timeout(&mut self) -> bool {
        let reason = messages::step_timeout(self.program(), SETUP_TIMEOUT_MS / 1000);
        self.fail(reason)
    }

    /// The provider's output says the tunnel can't come up (`message` is for the user).
    pub fn on_output_failure(&mut self, message: String) -> bool {
        self.fail(message)
    }

    /// The tunnel could not move on to its next step.
    pub fn on_step_error(&mut self, failure: Failure) -> bool {
        let failed = self.fail(failure.message);
        if failed {
            self.fixes = failure.fixes;
        }
        failed
    }

    pub fn stop(&mut self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.status = Status::Stopped;
        self.url = None;
        true
    }

    /// Why the tunnel is not live (`None` when it is).
    pub fn reason(&self) -> Option<String> {
        match self.status {
            Status::Live => None,
            Status::Starting => Some(messages::waiting_for(self.program())),
            Status::Failed => self.error.clone(),
            Status::Stopped => Some(messages::NOT_FORWARDED.into()),
        }
    }

    /// Stopped or failed -> Starting again, keeping the output (a new run starts in it).
    /// Ignored while active.
    pub fn restart(&mut self) -> bool {
        if self.is_active() {
            return false;
        }
        self.status = Status::Starting;
        self.url = None;
        self.error = None;
        self.run_lines = 0;
        true
    }

    /// The output lines of the current run.
    pub fn run_output(&self) -> &[String] {
        &self.output[self.output.len().saturating_sub(self.run_lines)..]
    }

    pub fn push_output(&mut self, line: &str) {
        self.output.push(strip_ansi(line));
        self.output_seq += 1;
        self.run_lines = (self.run_lines + 1).min(OUTPUT_LINES);
        let excess = self.output.len().saturating_sub(OUTPUT_LINES);
        self.output.drain(..excess);
    }

    /// A finished tunnel whose restart could not start its program: failed with `failure`.
    pub fn fail_to_start(&mut self, failure: Failure) {
        if !self.is_active() {
            self.set_failed(failure.message);
            self.fixes = failure.fixes;
        }
    }

    fn set_failed(&mut self, reason: String) {
        self.status = Status::Failed;
        self.url = None;
        self.error = Some(reason);
    }

    fn fail(&mut self, reason: String) -> bool {
        if !self.is_active() {
            return false;
        }
        self.set_failed(reason);
        true
    }

    fn program(&self) -> &'static str {
        provider(self.provider).program()
    }
}

/// Removes terminal escapes (CSI, OSC, other `ESC x`) and control characters except tab.
pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => skip_escape(&mut chars),
            c if c != '\t' && (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

/// Consumes the rest of an escape sequence whose `ESC` was just read.
fn skip_escape(chars: &mut Peekable<Chars>) {
    match chars.next() {
        Some('[') => {
            // CSI: parameters, then a final byte 0x40..=0x7E.
            let _ = chars.find(|c| ('\u{40}'..='\u{7e}').contains(c));
        }
        Some(']') => skip_osc(chars),
        _ => {}
    }
}

/// An OSC runs up to BEL or `ESC \`.
fn skip_osc(chars: &mut Peekable<Chars>) {
    while let Some(c) = chars.next() {
        match c {
            '\u{7}' => return,
            '\u{1b}' => {
                chars.next_if_eq(&'\\');
                return;
            }
            _ => {}
        }
    }
}

/// The longest output line quoted in an error.
const MAX_QUOTED_CHARS: usize = 200;

fn shorten(line: &str) -> String {
    match line.char_indices().nth(MAX_QUOTED_CHARS) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::parse;

    #[test]
    fn visibility_round_trip() {
        for v in [Visibility::Private, Visibility::Tenant, Visibility::Public, Visibility::Tailnet] {
            assert_eq!(Visibility::parse(v.as_str()), Some(v));
        }
        assert_eq!(Visibility::parse("Public"), None);
        assert_eq!(Visibility::parse(""), None);
    }

    fn tunnel(status: Status) -> Tunnel {
        Tunnel {
            id: "t1".into(),
            name: "localhost:3000".into(),
            project: "/p".into(),
            target: parse("3000").unwrap(),
            provider: ProviderId::Cloudflare,
            status,
            url: None,
            error: None,
            fixes: Vec::new(),
            output: vec![],
            run_lines: 0,
            output_seq: 0,
            auto_start: false,
            from_window: true,
            visibility: Visibility::Public,
            keep_url: false,
            devtunnel_id: None,
            https_port: None,
        }
    }

    #[test]
    fn url_makes_starting_live() {
        let mut t = tunnel(Status::Starting);
        assert!(t.on_url("https://a.trycloudflare.com"));
        assert_eq!((t.status, t.url.as_deref()), (Status::Live, Some("https://a.trycloudflare.com")));
    }

    #[test]
    fn url_is_ignored_unless_starting() {
        for status in [Status::Live, Status::Failed, Status::Stopped] {
            let mut t = tunnel(status);
            assert!(!t.on_url("https://a.trycloudflare.com"));
            assert_eq!((t.status, t.url), (status, None));
        }
    }

    #[test]
    fn exit_fails_active_tunnels_even_with_code_zero() {
        for status in [Status::Starting, Status::Live] {
            let mut t = tunnel(status);
            assert!(t.on_exit(0));
            assert_eq!(t.status, Status::Failed);
            assert_eq!(t.error.as_deref(), Some("cloudflared exited with code 0"));
        }
    }

    #[test]
    fn exit_reports_the_last_non_empty_line() {
        let mut t = tunnel(Status::Starting);
        t.push_output("first");
        t.push_output("  port in use  ");
        t.push_output("");
        assert!(t.on_exit(1));
        assert_eq!(t.error.as_deref(), Some("cloudflared exited with code 1: port in use"));
    }

    #[test]
    fn exit_quotes_at_most_200_chars() {
        let mut t = tunnel(Status::Starting);
        t.push_output(&"é".repeat(300));
        t.on_exit(1);
        assert_eq!(t.error, Some(format!("cloudflared exited with code 1: {}...", "é".repeat(200))));

        let mut t = tunnel(Status::Starting);
        t.push_output(&"x".repeat(200));
        t.on_exit(1);
        assert_eq!(t.error, Some(format!("cloudflared exited with code 1: {}", "x".repeat(200))));
    }

    #[test]
    fn exit_clears_the_url() {
        let mut t = tunnel(Status::Starting);
        t.on_url("https://a.trycloudflare.com");
        t.on_exit(2);
        assert_eq!(t.url, None);
    }

    #[test]
    fn exit_is_ignored_when_terminal() {
        for status in [Status::Failed, Status::Stopped] {
            let mut t = tunnel(status);
            assert!(!t.on_exit(1));
            assert_eq!((t.status, t.error), (status, None));
        }
    }

    #[test]
    fn poll_error_fails_with_its_text() {
        let mut t = tunnel(Status::Live);
        assert!(t.on_poll_error("boom"));
        assert_eq!((t.status, t.error.as_deref()), (Status::Failed, Some("cloudflared stopped: boom")));
        assert!(!t.on_poll_error("again"));
        assert_eq!(t.error.as_deref(), Some("cloudflared stopped: boom"));
    }

    #[test]
    fn timeout_only_fails_starting() {
        let mut t = tunnel(Status::Starting);
        assert!(t.on_timeout());
        assert_eq!(t.status, Status::Failed);
        assert_eq!(t.error.as_deref(), Some("cloudflared printed no URL within 30 seconds."));
        for status in [Status::Live, Status::Failed, Status::Stopped] {
            let mut t = tunnel(status);
            assert!(!t.on_timeout());
            assert_eq!((t.status, t.error), (status, None));
        }
    }

    #[test]
    fn setup_timeout_and_step_error_fail_active_tunnels() {
        let mut t = tunnel(Status::Starting);
        t.provider = ProviderId::DevTunnels;
        assert!(t.on_setup_timeout());
        assert_eq!(t.error.as_deref(), Some("devtunnel did not finish setting up the tunnel within 30 seconds."));
        let mut t = tunnel(Status::Starting);
        assert!(t.on_step_error(Failure::new("not allowed".into(), &[Fix::OpenPermissions])));
        assert_eq!((t.status, t.error.as_deref()), (Status::Failed, Some("not allowed")));
        assert_eq!(t.fixes, [Fix::OpenPermissions]);
        for status in [Status::Failed, Status::Stopped] {
            let mut t = tunnel(status);
            assert!(!t.on_setup_timeout());
            assert!(!t.on_step_error(Failure::new("x".into(), &[Fix::Install])));
            assert_eq!((t.error, t.fixes), (None, vec![]));
        }
    }

    #[test]
    fn stop_ends_active_tunnels_and_drops_the_url() {
        let mut t = tunnel(Status::Starting);
        t.on_url("https://a.trycloudflare.com");
        assert!(t.stop());
        assert_eq!((t.status, t.url.as_deref()), (Status::Stopped, None));
        assert!(!t.stop());
        let mut starting = tunnel(Status::Starting);
        assert!(starting.stop());
    }

    #[test]
    fn stop_is_ignored_when_failed() {
        let mut t = tunnel(Status::Failed);
        assert!(!t.stop());
        assert_eq!(t.status, Status::Failed);
    }

    #[test]
    fn reason_per_status() {
        let mut t = tunnel(Status::Starting);
        assert_eq!(t.reason().as_deref(), Some("Waiting for cloudflared..."));
        t.on_url("https://a.trycloudflare.com");
        assert_eq!(t.reason(), None);
        t.on_exit(1);
        assert_eq!(t.reason().as_deref(), Some("cloudflared exited with code 1"));
        assert_eq!(tunnel(Status::Stopped).reason().as_deref(), Some("Not forwarded"));
    }

    #[test]
    fn restart_resets_a_finished_tunnel_and_keeps_output() {
        for status in [Status::Failed, Status::Stopped] {
            let mut t = tunnel(status);
            t.error = Some("boom".into());
            t.push_output("old line");
            assert!(t.restart());
            assert_eq!((t.status, t.url.clone(), t.error.clone()), (Status::Starting, None, None));
            assert_eq!(t.output, ["old line"]);
            assert_eq!(t.run_lines, 0);
        }
    }

    #[test]
    fn an_exit_after_a_restart_quotes_only_the_new_run() {
        let mut t = tunnel(Status::Starting);
        t.push_output("old: port in use");
        assert!(t.on_exit(1));
        assert!(t.restart());
        assert!(t.on_exit(2));
        assert_eq!(t.error.as_deref(), Some("cloudflared exited with code 2"));

        assert!(t.restart());
        t.push_output("new: bad config");
        t.push_output("");
        assert!(t.on_exit(3));
        assert_eq!(t.error.as_deref(), Some("cloudflared exited with code 3: new: bad config"));
    }

    #[test]
    fn a_run_longer_than_the_kept_output_quotes_its_last_line() {
        let mut t = tunnel(Status::Starting);
        for i in 0..OUTPUT_LINES + 5 {
            t.push_output(&format!("line {i}"));
        }
        assert_eq!(t.run_lines, OUTPUT_LINES);
        t.on_exit(1);
        assert_eq!(t.error.as_deref(), Some("cloudflared exited with code 1: line 204"));
    }

    #[test]
    fn restart_is_ignored_while_active() {
        for status in [Status::Starting, Status::Live] {
            let mut t = tunnel(status);
            assert!(!t.restart());
            assert_eq!(t.status, status);
        }
    }

    #[test]
    fn strips_colours_and_cursor_moves() {
        assert_eq!(strip_ansi("\x1b[32mINF\x1b[0m started"), "INF started");
        assert_eq!(strip_ansi("\x1b[2K\x1b[1Gline\x1b[?25h"), "line");
    }

    #[test]
    fn strips_osc_hyperlinks_with_either_terminator() {
        assert_eq!(strip_ansi("\x1b]8;;https://a.b\x1b\\link\x1b]8;;\x1b\\"), "link");
        assert_eq!(strip_ansi("\x1b]0;title\x07text"), "text");
    }

    #[test]
    fn strips_two_byte_escapes_and_a_lone_trailing_esc() {
        assert_eq!(strip_ansi("a\x1b=b\x1b7c"), "abc");
        assert_eq!(strip_ansi("end\x1b"), "end");
        assert_eq!(strip_ansi("\x1b[31"), "");
    }

    #[test]
    fn strips_control_chars_but_keeps_tabs() {
        assert_eq!(strip_ansi("a\tb\rc\x07d\x00e"), "a\tbcde");
    }

    #[test]
    fn plain_and_non_ascii_text_is_unchanged() {
        for s in ["", "plain text", "zażółć gęślą 日本語 ✓ 🚀"] {
            assert_eq!(strip_ansi(s), s);
        }
    }

    #[test]
    fn push_output_stores_stripped_lines_and_counts_past_the_cap() {
        let mut t = tunnel(Status::Starting);
        t.push_output("\x1b[32mINF\x1b[0m up");
        assert_eq!((t.output.as_slice(), t.output_seq), (["INF up".to_string()].as_slice(), 1));
        for i in 0..OUTPUT_LINES + 3 {
            t.push_output(&format!("l{i}"));
        }
        assert_eq!((t.output.len(), t.output_seq), (OUTPUT_LINES, OUTPUT_LINES as u64 + 4));
    }

    #[test]
    fn output_keeps_the_last_lines() {
        let mut t = tunnel(Status::Starting);
        for i in 0..OUTPUT_LINES + 5 {
            t.push_output(&format!("line {i}"));
        }
        assert_eq!(t.output.len(), OUTPUT_LINES);
        assert_eq!(t.output.first().map(String::as_str), Some("line 5"));
        assert_eq!(t.output.last().map(String::as_str), Some("line 204"));
    }
}
