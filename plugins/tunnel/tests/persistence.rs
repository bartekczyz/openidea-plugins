//! Remembering each project's tunnels and starting the auto-start ones, through the mock IDE.

mod common;

use common::{Ide, ROOT};
use openidea_plugin::host::storage;
use openidea_plugin::{Event, ProcessOutput};
use serde_json::{Value, json};

const CAPABILITIES: [&str; 7] =
    ["project.read", "storage", "clipboard", "events", "process:cloudflared", "process:devtunnel", "process:tailscale"];
const SIGNED_IN: &str = include_str!("fixtures/devtunnel-user-show.json");
const ADD_5173: &str = r#"{"op":"add","target":"5173","provider":"cloudflare"}"#;
const LATER: &str = "/later";

fn ide() -> Ide {
    let ide = Ide::with_capabilities(&CAPABILITIES);
    ide.host.on_process("devtunnel", |_, _| {
        Ok(ProcessOutput { status: Some(0), stdout: SIGNED_IN.into(), stderr: String::new() })
    });
    ide
}

fn update(ide: &mut Ide, id: &str, fields: &str) {
    ide.send(&format!(r#"{{"op":"update","id":"{id}",{fields}}}"#)).unwrap();
}

/// The tunnels the page shows for the window's project, after a snapshot.
fn shown(ide: &mut Ide) -> Vec<Value> {
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    ide.last_state()["tunnels"].as_array().expect("tunnels").clone()
}

/// The stored tunnels of every project, parsed.
fn saved(ide: &Ide) -> Vec<Value> {
    let values = ide.host.storage().into_iter().filter(|(k, _)| k.starts_with("tunnels:")).map(|(_, v)| v);
    values.map(|v| serde_json::from_str(&v).expect("stored JSON")).collect()
}

fn poll_timers(ide: &Ide) -> Vec<String> {
    ide.host.timers().into_keys().filter(|id| id.starts_with("poll:")).collect()
}

/// Adds a Cloudflare tunnel to 5173 that starts when the project opens, then stops it.
fn add_auto_start(ide: &mut Ide) {
    ide.send(ADD_5173).unwrap();
    update(ide, "t1", r#""autoStart":true"#);
    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
}

#[test]
fn tunnels_come_back_stopped_after_a_restart() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "tailnet", "keep"]).unwrap();
    update(&mut ide, "t1", r#""name":"web","visibility":"Public""#);
    ide.restart();
    let tunnels = shown(&mut ide);
    assert_eq!(tunnels.len(), 1);
    let t = &tunnels[0];
    assert_eq!(
        json!([t["name"], t["target"], t["provider"], t["visibility"], t["keepUrl"], t["autoStart"], t["status"]]),
        json!(["web", "localhost:3000", "tailscale", "Public", true, false, "stopped"])
    );
}

#[test]
fn the_stored_value_is_versioned_and_holds_no_runtime_state() {
    let mut ide = ide();
    ide.send(ADD_5173).unwrap();
    let stored = saved(&ide);
    assert_eq!(
        stored,
        [json!({"version": 1, "tunnels": [{
            "name": "localhost:5173",
            "target": "http://localhost:5173",
            "provider": "cloudflare",
            "visibility": "public",
            "keep_url": false,
            "auto_start": false,
        }]})]
    );
}

#[test]
fn activation_without_auto_start_tunnels_makes_no_process_calls() {
    let mut ide = ide();
    ide.send(ADD_5173).unwrap();
    ide.run("stop-all", None).unwrap();
    ide.restart();
    assert!(ide.host.process_runs().is_empty());
    assert!(poll_timers(&ide).is_empty());
    assert!(ide.notifications().is_empty());
    assert_eq!(shown(&mut ide)[0]["status"], "stopped");
}

#[test]
fn an_auto_start_tunnel_starts_on_startup_and_stops_when_its_project_closes() {
    let mut ide = ide();
    add_auto_start(&mut ide);
    assert!(poll_timers(&ide).is_empty());

    ide.restart();
    assert_eq!(poll_timers(&ide).len(), 1, "started by the activation");
    assert!(ide.host.process_runs().is_empty());
    assert!(ide.notifications().is_empty());

    // The event has no window; the state it posts shows the tunnel stopped.
    ide.host.set_project_root(None);
    ide.deliver(Event::ProjectClosed(ROOT.into()));
    let state = ide.last_state();
    assert_eq!((&state["window"], &state["tunnels"][0]["status"]), (&json!(false), &json!("stopped")));
}

#[test]
fn a_tunnel_started_on_startup_shows_its_changes_without_a_window() {
    let mut ide = ide();
    add_auto_start(&mut ide);
    ide.restart();
    let timer = poll_timers(&ide).pop().unwrap();
    // Its timer has no window: the state goes to the page still on the project.
    ide.host.set_project_root(None);
    ide.advance(31_000);
    ide.fire(&timer);
    let state = ide.last_state();
    assert_eq!((&state["window"], &state["project"]), (&json!(false), &json!(ROOT)));
    assert_eq!(state["tunnels"][0]["status"], "failed");
}

#[test]
fn a_project_opened_later_auto_starts_on_its_first_window_call() {
    let mut ide = ide();
    ide.host.set_project_root(Some(LATER));
    add_auto_start(&mut ide);
    ide.host.set_project_root(Some(ROOT));
    ide.restart();
    assert!(poll_timers(&ide).is_empty(), "not open at startup");

    // Opened: a call from another project's window starts nothing of it.
    ide.host.add_project(LATER);
    shown(&mut ide);
    assert!(poll_timers(&ide).is_empty());
    // Its own window's first call does.
    ide.host.set_project_root(Some(LATER));
    let tunnels = shown(&mut ide);
    assert_eq!(tunnels.len(), 1);
    assert_eq!(tunnels[0]["status"], "starting");
    assert_eq!(poll_timers(&ide).len(), 1);
}

#[test]
fn a_reopened_project_loads_and_auto_starts_again() {
    let mut ide = ide();
    add_auto_start(&mut ide);
    ide.restart();
    ide.deliver(Event::ProjectClosed(ROOT.into()));

    let tunnels = shown(&mut ide);
    assert_eq!(tunnels.len(), 1, "the closed project's tunnel is replaced, not doubled");
    assert_eq!((&tunnels[0]["status"], &tunnels[0]["autoStart"]), (&json!("starting"), &json!(true)));
    assert_ne!(tunnels[0]["id"], "t1");
}

#[test]
fn the_last_poll_of_a_replaced_tunnel_shows_its_replacement() {
    let mut ide = ide();
    add_auto_start(&mut ide);
    ide.restart();
    let old = poll_timers(&ide).pop().unwrap();
    ide.deliver(Event::ProjectClosed(ROOT.into()));
    // Reopened: the old tunnel's timer is the first call of its window.
    ide.fire(&old);
    let state = ide.last_state();
    assert_eq!(state["window"], true);
    let t = &state["tunnels"][0];
    assert_eq!((&t["id"], &t["status"]), (&json!("t2"), &json!("starting")));
}

#[test]
fn a_failed_write_is_tried_again() {
    let mut ide = ide();
    ide.host = ide.host.with_capabilities(&["project.read", "clipboard", "events", "process:cloudflared"]);
    ide.send(ADD_5173).unwrap();
    assert!(saved(&ide).is_empty());
    ide.host = ide.host.with_capabilities(&CAPABILITIES);
    shown(&mut ide);
    assert_eq!(saved(&ide)[0]["tunnels"][0]["target"], "http://localhost:5173");
}

#[test]
fn a_failed_auto_start_is_told_to_the_project() {
    let mut ide = ide();
    add_auto_start(&mut ide);
    ide.host = ide.host.with_capabilities(&["project.read", "storage", "clipboard", "events"]);
    ide.restart();
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].notification.body.starts_with("cloudflared is not allowed"), "{}", errors[0].notification.body);
    assert_eq!(shown(&mut ide)[0]["status"], "stopped", "nothing ran");
}

#[test]
fn a_kept_dev_tunnel_id_is_remembered() {
    let mut ide = ide();
    // FNV-1a 64, as the plugin hashes roots.
    let hash = ROOT.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    storage::set(&format!("devtunnel:{hash:016x}:x.euw"), "private\t1\t1\thttp://localhost:3000").unwrap();
    ide.forward_with(&["3000", "devtunnel", "private", "keep"]).unwrap();
    assert_eq!(saved(&ide)[0]["tunnels"][0]["devtunnel_id"], "x.euw");

    ide.restart();
    update(&mut ide, "t1", r#""name":"api""#);
    let entry = &saved(&ide)[0]["tunnels"][0];
    assert_eq!((&entry["name"], &entry["devtunnel_id"]), (&json!("api"), &json!("x.euw")));
}

#[test]
fn a_kept_tailscale_port_is_remembered() {
    let mut ide = ide();
    ide.forward_with(&["3000", "tailscale", "tailnet", "new"]).unwrap();
    ide.forward_with(&["3001", "tailscale", "tailnet", "keep"]).unwrap();
    let tunnels = &saved(&ide)[0]["tunnels"];
    assert_eq!(tunnels[0].get("tailscale_https_port"), None, "not kept");
    assert_eq!(tunnels[1]["tailscale_https_port"], 8443);

    ide.restart();
    update(&mut ide, "t2", r#""name":"api""#);
    assert_eq!(saved(&ide)[0]["tunnels"][1]["tailscale_https_port"], 8443);
}

#[test]
fn remove_deletes_the_tunnel_from_storage() {
    let mut ide = ide();
    ide.send(ADD_5173).unwrap();
    ide.send(r#"{"op":"add","target":"3000","provider":"cloudflare"}"#).unwrap();
    ide.send(r#"{"op":"remove","id":"t1"}"#).unwrap();
    assert_eq!(saved(&ide)[0]["tunnels"].as_array().unwrap().len(), 1);
    ide.send(r#"{"op":"remove","id":"t2"}"#).unwrap();
    assert!(saved(&ide).is_empty());
    ide.restart();
    assert!(shown(&mut ide).is_empty());
}

#[test]
fn projects_are_remembered_apart() {
    let mut ide = ide();
    ide.send(ADD_5173).unwrap();
    ide.host.set_project_root(Some(LATER));
    ide.send(r#"{"op":"add","target":"3000","provider":"cloudflare"}"#).unwrap();
    ide.restart();
    assert_eq!(shown(&mut ide)[0]["target"], "localhost:3000");
    ide.host.set_project_root(Some(ROOT));
    assert_eq!(shown(&mut ide)[0]["target"], "localhost:5173");
}
