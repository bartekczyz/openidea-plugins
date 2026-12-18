//! Sharing with Tailscale serve and Funnel, through the mock IDE. Mock children never exit or
//! print a URL, so output handling is covered by the supervisor's and the plugin's unit tests;
//! the HTTPS port each tunnel got shows in the ports kept tunnels store.

mod common;

use common::Ide;
use openidea_plugin::{Error, NotificationAction, NotificationLevel, ProcessOutput};
use serde_json::{Value, json};
use tunnel::messages::{NO_ADMIN_LINK, NO_TUNNEL};

const CAPABILITIES: [&str; 5] = ["project.read", "storage", "clipboard", "events", "process:tailscale"];
const FUNNEL_FULL: &str =
    "All HTTPS ports Tailscale Funnel allows (443, 8443, 10000) are in use. Stop a Tailscale tunnel first.";

fn ide() -> Ide {
    Ide::with_capabilities(&CAPABILITIES)
}

fn stored(ide: &Ide, prefix: &str) -> Vec<String> {
    ide.host.storage().into_iter().filter(|(k, _)| k.starts_with(prefix)).map(|(_, v)| v).collect()
}

/// The HTTPS port stored for the kept tunnel to `origin`.
fn kept_port(ide: &Ide, origin: &str) -> Option<String> {
    let key = |k: &String| k.starts_with("tailscale-port:") && k.ends_with(&format!(":{origin}"));
    ide.host.storage().into_iter().find(|(k, _)| key(k)).map(|(_, v)| v)
}

fn poll_timers(ide: &Ide) -> usize {
    ide.host.timers().keys().filter(|id| id.starts_with("poll:")).count()
}

#[test]
fn forward_starts_a_tunnel_and_remembers_the_choices() {
    let mut ide = ide();
    assert_eq!(ide.forward_with(&["5173", "tailscale", "tailnet", "new"]), Ok(None));
    assert_eq!(poll_timers(&ide), 1);
    assert!(ide.errors().is_empty());
    assert!(ide.host.process_runs().is_empty(), "no setup command");
    assert_eq!(stored(&ide, "last-provider:"), ["tailscale"]);
    assert_eq!(stored(&ide, "tailscale-visibility:"), ["tailnet"]);
    assert_eq!(stored(&ide, "tailscale-keep:"), ["new"]);
    assert!(stored(&ide, "tailscale-port:").is_empty(), "a tunnel not kept stores no port");
    let row = ide.last_state()["tunnels"][0].clone();
    assert_eq!((row["provider"].as_str(), row["visibility"].as_str()), (Some("tailscale"), Some("Tailnet")));

    assert_eq!(ide.forward_with(&["3000", "tailscale", "public", "keep"]), Ok(None));
    assert_eq!(poll_timers(&ide), 2);
    assert_eq!(ide.last_state()["tunnels"][1]["visibility"], "Public");
    assert_eq!(ide.last_state()["tunnels"][1]["visibilityId"], "public");
    assert_eq!(row["visibilityId"], "tailnet");
    // The tailnet tunnel holds 443.
    assert_eq!(kept_port(&ide, "http://localhost:3000").as_deref(), Some("8443"));
    // Dev Tunnels keeps its own picks.
    assert!(stored(&ide, "devtunnel-").is_empty());
}

#[test]
fn ports_are_shared_and_funnel_has_three() {
    let mut ide = ide();
    for (port, want) in [("3000", "443"), ("3001", "8443"), ("3002", "10000")] {
        assert_eq!(ide.forward_with(&[port, "tailscale", "tailnet", "keep"]), Ok(None));
        assert_eq!(kept_port(&ide, &format!("http://localhost:{port}")).as_deref(), Some(want));
    }
    assert_eq!(ide.forward_with(&["3003", "tailscale", "public", "keep"]), Ok(None));
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].notification.title, "Couldn't share localhost:3003");
    assert_eq!(errors[0].notification.body, FUNNEL_FULL);
    assert!(errors[0].actions.is_empty());
    assert_eq!(poll_timers(&ide), 3, "nothing spawned");
    assert_eq!(stored(&ide, "last-target:"), ["3002"]);

    assert_eq!(ide.forward_with(&["3004", "tailscale", "tailnet", "keep"]), Ok(None));
    assert_eq!(kept_port(&ide, "http://localhost:3004").as_deref(), Some("8444"));
}

#[test]
fn a_stopped_tunnel_frees_its_port() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "public", "new"]).unwrap();
    ide.run("stop", Some("t1")).unwrap();
    ide.forward_with(&["3001", "tailscale", "public", "keep"]).unwrap();
    assert_eq!(kept_port(&ide, "http://localhost:3001").as_deref(), Some("443"));
}

#[test]
fn a_kept_port_is_left_to_its_tunnel_while_others_are_free() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "public", "keep"]).unwrap();
    ide.run("stop", Some("t1")).unwrap();
    ide.forward_with(&["3001", "tailscale", "public", "keep"]).unwrap();
    assert_eq!(kept_port(&ide, "http://localhost:3001").as_deref(), Some("8443"));
    ide.forward_with(&["3002", "tailscale", "tailnet", "keep"]).unwrap();
    assert_eq!(kept_port(&ide, "http://localhost:3002").as_deref(), Some("10000"));
    ide.forward_with(&["3003", "tailscale", "tailnet", "keep"]).unwrap();
    assert_eq!(kept_port(&ide, "http://localhost:3003").as_deref(), Some("8444"));

    ide.forward_with(&["3000", "tailscale", "public", "keep"]).unwrap();
    assert!(ide.errors().is_empty());
    assert_eq!(kept_port(&ide, "http://localhost:3000").as_deref(), Some("443"));
}

#[test]
fn a_kept_port_taken_for_now_stays_kept() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "public", "keep"]).unwrap();
    ide.run("stop", Some("t1")).unwrap();
    // 8443, 10000, then 443: the only free one left.
    for port in ["3001", "3002", "3003"] {
        ide.forward_with(&[port, "tailscale", "public", "new"]).unwrap();
    }
    ide.run("stop", Some("t2")).unwrap();
    // Runs on 8443 this time.
    ide.forward_with(&["3000", "tailscale", "public", "keep"]).unwrap();
    assert!(ide.errors().is_empty());
    assert_eq!(poll_timers(&ide), 3);
    assert_eq!(kept_port(&ide, "http://localhost:3000").as_deref(), Some("443"));
}

#[test]
fn a_kept_url_reuses_its_port_after_a_restart() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "tailnet", "new"]).unwrap();
    ide.forward_with(&["3001", "tailscale", "tailnet", "new"]).unwrap();
    ide.forward_with(&["3002", "tailscale", "tailnet", "keep"]).unwrap();
    assert_eq!(kept_port(&ide, "http://localhost:3002").as_deref(), Some("10000"));

    ide.restart();
    ide.forward_with(&["3002", "tailscale", "tailnet", "keep"]).unwrap();
    assert!(ide.errors().is_empty());
    assert_eq!(kept_port(&ide, "http://localhost:3002").as_deref(), Some("10000"));
    // Its port is taken: the next tunnel gets the first free one.
    ide.forward_with(&["3003", "tailscale", "tailnet", "keep"]).unwrap();
    assert_eq!(kept_port(&ide, "http://localhost:3003").as_deref(), Some("443"));
}

#[test]
fn a_refused_tailscale_offers_to_open_permissions() {
    let mut ide = Ide::new();
    assert_eq!(ide.forward_with(&["5173", "tailscale", "tailnet", "new"]), Ok(None));
    assert_eq!(poll_timers(&ide), 0);
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].notification.body.starts_with("tailscale is not allowed"), "{}", errors[0].notification.body);
    assert_eq!(errors[0].actions, [NotificationAction::new("Open Permissions", "open-permissions")]);
}

#[test]
fn open_admin_needs_a_tunnel_with_a_link() {
    let mut ide = ide();
    assert_eq!(ide.run("open-admin", Some("t9")), Err(Error::NotFound(NO_TUNNEL.into())));
    ide.forward_with(&["5173", "tailscale", "tailnet", "new"]).unwrap();
    assert_eq!(ide.run("open-admin", Some("t1")), Err(Error::NotFound(NO_ADMIN_LINK.into())));
    assert!(ide.host.opened_urls().is_empty());
}

const ADD_3000: &str = r#"{"op":"add","target":"3000","provider":"tailscale"}"#;

fn add_errors(ide: &Ide) -> Vec<Value> {
    ide.posted_op("add-result").into_iter().map(|m| m["error"].clone()).collect()
}

#[test]
fn the_window_lists_and_adds_tailscale() {
    let mut ide = ide();
    assert_eq!(ide.send(r#"{"op":"snapshot"}"#), Ok(()));
    let providers = ide.last_state()["providers"].clone();
    assert_eq!(providers[2]["id"], "tailscale");
    assert_eq!(providers[2]["name"], "Tailscale");
    assert_eq!(providers[2]["note"], "Tailnet or public (Funnel) link; needs Tailscale running");
    assert_eq!(providers[2]["available"], true);

    // No choices yet: tailnet, a new URL each time.
    assert_eq!(ide.send(ADD_3000), Ok(()));
    assert_eq!(add_errors(&ide), [Value::Null]);
    let row = ide.last_state()["tunnels"][0].clone();
    assert_eq!((row["provider"].as_str(), row["visibility"].as_str()), (Some("tailscale"), Some("Tailnet")));
    assert_eq!(stored(&ide, "last-provider:"), ["tailscale"]);
    assert!(stored(&ide, "tailscale-port:").is_empty());
}

#[test]
fn the_window_shows_a_refused_start() {
    let mut ide = ide();
    for port in ["4000", "4001", "4002"] {
        ide.forward_with(&[port, "tailscale", "public", "keep"]).unwrap();
    }
    assert_eq!(ide.send(ADD_3000), Ok(()));
    assert_eq!(add_errors(&ide), [json!(FUNNEL_FULL)]);
    assert_eq!(ide.last_state()["tunnels"].as_array().unwrap().len(), 3);
    assert_eq!(ide.last_state()["providers"][2]["available"], true, "a full house is not the provider's fault");
}

#[test]
fn a_refused_tailscale_in_the_window_has_its_fix() {
    let mut ide = Ide::new();
    assert_eq!(ide.send(ADD_3000), Ok(()));
    let error = add_errors(&ide)[0].as_str().unwrap().to_owned();
    assert!(error.starts_with("tailscale is not allowed"), "{error}");
    let provider = &ide.last_state()["providers"][2];
    assert_eq!((provider["available"].clone(), provider["fixes"].clone()), (json!(false), json!(["permissions"])));
}

const VERIFY: &str = "tailscale:verify";
// Reconstructed from the tailscale source, not recorded: 8443 in the background, 443 in a
// foreground Funnel session.
const SERVE_STATUS: &str = include_str!("fixtures/tailscale-serve-status.json");

/// `tailscale serve status --json` prints `stdout` and exits with `status`.
fn serve_status(ide: &Ide, status: i32, stdout: &'static str) {
    ide.host.on_process("tailscale", move |_, _| {
        Ok(ProcessOutput { status: Some(status), stdout: stdout.into(), stderr: String::new() })
    });
}

fn warnings(ide: &Ide) -> Vec<(String, String)> {
    ide.notifications()
        .into_iter()
        .filter(|n| n.notification.level == NotificationLevel::Warning)
        .map(|n| (n.notification.title, n.notification.body))
        .collect()
}

#[test]
fn a_serve_config_left_after_stop_is_reported() {
    let mut ide = ide();
    // On 443 and 8443.
    ide.forward_with(&["3000", "tailscale", "public", "new"]).unwrap();
    ide.forward_with(&["3001", "tailscale", "public", "new"]).unwrap();
    assert!(!ide.host.timers().contains_key(VERIFY), "checked only after a stop");
    ide.run("stop-all", None).unwrap();
    serve_status(&ide, 0, SERVE_STATUS);
    ide.fire(VERIFY);

    let runs = ide.host.process_runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (runs[0].program.as_str(), runs[0].args.as_slice()),
        ("tailscale", &["serve", "status", "--json"].map(String::from)[..])
    );
    assert_eq!(runs[0].cwd.as_deref(), Some(ide.ctx().project().unwrap().root().unwrap().as_str()));
    // 443 is only in a foreground session: that goes with its process.
    let funnel_off = "Turn it off with `tailscale funnel --https=8443 off`";
    assert_eq!(warnings(&ide), [("Tailscale still serves port 8443".to_string(), funnel_off.to_string())]);
}

#[test]
fn a_removed_serve_config_is_not_reported() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "tailnet", "new"]).unwrap();
    ide.run("stop-all", None).unwrap();
    serve_status(&ide, 0, "{}\n");
    ide.fire(VERIFY);
    assert_eq!(ide.host.process_runs().len(), 1);
    assert!(warnings(&ide).is_empty());
}

#[test]
fn a_failed_status_says_nothing() {
    let mut ide = ide();
    for (id, status, stdout) in [("t1", 1, SERVE_STATUS), ("t2", 0, "No serve config\n")] {
        ide.forward_with(&["5173", "tailscale", "tailnet", "new"]).unwrap();
        ide.send(&format!(r#"{{"op":"remove","id":"{id}"}}"#)).unwrap();
        serve_status(&ide, status, stdout);
        ide.fire(VERIFY);
    }
    assert_eq!(ide.host.process_runs().len(), 2);
    assert!(warnings(&ide).is_empty());
    assert!(!ide.host.timers().contains_key(VERIFY), "the recorded ports are cleared");
}

#[test]
fn a_port_a_new_tunnel_serves_is_not_reported() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "public", "new"]).unwrap();
    ide.forward_with(&["3001", "tailscale", "public", "new"]).unwrap();
    ide.run("stop", Some("t2")).unwrap();
    // The next tunnel takes 8443 again before the check.
    ide.forward_with(&["3002", "tailscale", "public", "new"]).unwrap();
    serve_status(&ide, 0, SERVE_STATUS);
    ide.fire(VERIFY);
    assert!(warnings(&ide).is_empty());
}

fn update(ide: &mut Ide, id: &str, fields: &str) {
    ide.send(&format!(r#"{{"op":"update","id":"{id}",{fields}}}"#)).unwrap();
}

#[test]
fn keeping_the_url_of_a_running_tunnel_keeps_its_port() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "tailnet", "new"]).unwrap();
    ide.forward_with(&["3001", "tailscale", "tailnet", "new"]).unwrap();
    update(&mut ide, "t2", r#""keepUrl":true"#);
    assert_eq!(kept_port(&ide, "http://localhost:3001").as_deref(), Some("8443"));

    update(&mut ide, "t2", r#""keepUrl":false"#);
    assert_eq!(kept_port(&ide, "http://localhost:3001"), None);
    // A stopped tunnel holds no port to keep.
    ide.run("stop", Some("t1")).unwrap();
    update(&mut ide, "t1", r#""keepUrl":true"#);
    assert_eq!(kept_port(&ide, "http://localhost:3000"), None);
}

#[test]
fn an_edit_to_public_moves_a_tunnel_to_a_funnel_port() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "tailnet", "new"]).unwrap();
    ide.forward_with(&["3001", "tailscale", "tailnet", "new"]).unwrap();
    ide.forward_with(&["3002", "tailscale", "tailnet", "new"]).unwrap();
    ide.forward_with(&["3003", "tailscale", "tailnet", "keep"]).unwrap();
    assert_eq!(kept_port(&ide, "http://localhost:3003").as_deref(), Some("8444"));
    // Every Funnel port is taken: the restart is refused and the tunnel ends failed.
    update(&mut ide, "t4", r#""visibility":"Public""#);
    assert_eq!(ide.last_state()["tunnels"][3]["status"], "failed");
    assert_eq!(ide.errors().last().unwrap().notification.body, FUNNEL_FULL);

    ide.run("stop", Some("t1")).unwrap();
    ide.run("retry", Some("t4")).unwrap();
    assert_eq!(ide.last_state()["tunnels"][3]["status"], "starting");
    // 8444 is no Funnel port: the kept one is now 443.
    assert_eq!(kept_port(&ide, "http://localhost:3003").as_deref(), Some("443"));
}
