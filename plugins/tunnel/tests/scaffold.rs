//! The public surface of the scaffold, through the crate boundary (MockHost).

use openidea_plugin::mock::MockHost;
use openidea_plugin::{Error, Plugin};
use tunnel::TunnelPlugin;
use tunnel::failure::{Fix, classify};
use tunnel::messages::{INVALID_TARGET, TOO_MANY};
use tunnel::target::{Scheme, parse};
use tunnel::timer::{is_poll_timer, poll_timer_id};

#[test]
fn unknown_command_is_an_error() {
    let host = MockHost::install();
    let result = TunnelPlugin.run_command("nope", &host.invocation(), None);
    assert_eq!(result, Err(Error::Failed("unknown command nope".into())));
}

#[test]
fn target_round_trip() {
    let target = parse(" https://host:8443/ ").unwrap();
    assert_eq!(target.scheme, Scheme::Https);
    assert_eq!((target.host.as_str(), target.port), ("host", 8443));
    assert_eq!(target.label(), "host:8443");
    assert_eq!(target.origin(), "https://host:8443");
    assert_eq!(parse("0"), Err(INVALID_TARGET.to_string()));
}

#[test]
fn timer_ids_are_per_root() {
    assert!(is_poll_timer(&poll_timer_id("/project")));
    assert_ne!(poll_timer_id("/a"), poll_timer_id("/b"));
}

#[test]
fn failures_carry_fixes() {
    let denied = classify(&Error::Denied("process:cloudflared".into()), "cloudflared");
    assert_eq!(denied.fixes, [Fix::OpenPermissions]);
    assert!(denied.message.starts_with("cloudflared is not allowed"));
    let full = classify(&Error::Invalid("too many processes".into()), "cloudflared");
    assert_eq!((full.message.as_str(), full.fixes.len()), (TOO_MANY, 0));
}
