//! One tunnel and how its state changes (pure).

use crate::messages;
use crate::provider::{ProviderId, provider};
use crate::target::Target;

/// How long a starting tunnel may take to print its URL.
pub const URL_TIMEOUT_MS: u64 = 30_000;
/// How many output lines a tunnel keeps.
pub const OUTPUT_LINES: usize = 200;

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
    /// Root of the project that owns it.
    pub project: String,
    pub target: Target,
    pub provider: ProviderId,
    pub status: Status,
    pub url: Option<String>,
    pub error: Option<String>,
    /// The last `OUTPUT_LINES` lines of both streams: per poll, stdout lines then stderr lines.
    pub output: Vec<String>,
    pub started_at_ms: u64,
    /// Whether it was started from a window (so a window may show prompts for it).
    pub from_window: bool,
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
        let last = self.output.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty());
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

    pub fn stop(&mut self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.status = Status::Stopped;
        self.url = None;
        true
    }

    pub fn push_output(&mut self, line: &str) {
        self.output.push(line.to_string());
        let excess = self.output.len().saturating_sub(OUTPUT_LINES);
        self.output.drain(..excess);
    }

    fn fail(&mut self, reason: String) -> bool {
        if !self.is_active() {
            return false;
        }
        self.status = Status::Failed;
        self.url = None;
        self.error = Some(reason);
        true
    }

    fn program(&self) -> &'static str {
        provider(self.provider).program()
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

    fn tunnel(status: Status) -> Tunnel {
        Tunnel {
            id: "t1".into(),
            project: "/p".into(),
            target: parse("3000").unwrap(),
            provider: ProviderId::Cloudflare,
            status,
            url: None,
            error: None,
            output: vec![],
            started_at_ms: 0,
            from_window: true,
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
