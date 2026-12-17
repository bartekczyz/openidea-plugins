//! Editing a tunnel from the details pane: `update`, its restart rules and its output.

mod common;

use common::{Ide, ROOT};
use serde_json::{Value, json};
use tunnel::messages::{INVALID_TARGET, SETTINGS_CHANGED};

const ADD_5173: &str = r#"{"op":"add","target":"5173","provider":"cloudflare"}"#;
const NO_PROCESS: [&str; 4] = ["project.read", "storage", "clipboard", "events"];

fn first(ide: &Ide) -> Value {
    ide.last_state()["tunnels"][0].clone()
}

fn update(ide: &mut Ide, fields: &str) -> Value {
    ide.send(&format!(r#"{{"op":"update","id":"t1",{fields}}}"#)).unwrap();
    ide.posted_op("update-result").pop().expect("an update-result")
}

fn timer_id(ide: &Ide) -> String {
    ide.host.timers().into_keys().next().expect("a pending timer")
}

/// A started tunnel that has been polled once (the mock child prints no URL, so it stays starting).
fn running() -> Ide {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    let id = timer_id(&ide);
    ide.fire(&id);
    ide
}

#[test]
fn renaming_updates_the_table_at_once() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    let result = update(&mut ide, r#""name":"web""#);
    assert_eq!(result, json!({"op": "update-result", "project": ROOT, "id": "t1", "error": null, "notice": null}));
    assert_eq!(first(&ide)["name"], "web");
    assert_eq!(first(&ide)["target"], "localhost:5173");
}

#[test]
fn an_invalid_target_is_refused_and_the_tunnel_is_untouched() {
    let mut ide = running();
    let result = update(&mut ide, r#""name":"web","target":"abc""#);
    assert_eq!(result["error"], INVALID_TARGET);
    assert_eq!(result["notice"], Value::Null);
    let tunnel = first(&ide);
    assert_eq!(
        (&tunnel["target"], &tunnel["name"], &tunnel["status"]),
        (&json!("localhost:5173"), &json!("localhost:5173"), &json!("starting"))
    );
    assert_eq!(ide.host.timers().len(), 1);
}

#[test]
fn changing_the_target_of_a_running_tunnel_restarts_it_in_place() {
    let mut ide = running();
    assert_eq!(first(&ide)["status"], "starting", "the mock child never prints a URL");
    let result = update(&mut ide, r#""target":"4000""#);
    assert_eq!(result["error"], Value::Null);
    assert_eq!(result["notice"], SETTINGS_CHANGED);
    let tunnel = first(&ide);
    assert_eq!(
        (&tunnel["id"], &tunnel["target"], &tunnel["status"]),
        (&json!("t1"), &json!("localhost:4000"), &json!("starting"))
    );
    assert_eq!(ide.last_state()["tunnels"].as_array().unwrap().len(), 1);
    assert_eq!(ide.host.timers().len(), 1, "polled again under the same timer");
    // The new child prints its own start line.
    let id = timer_id(&ide);
    ide.fire(&id);
    assert_eq!(first(&ide)["output"], json!(["started: cloudflared", "started: cloudflared"]));
}

#[test]
fn changing_the_target_of_a_stopped_tunnel_starts_nothing() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    let result = update(&mut ide, r#""target":"4000""#);
    assert_eq!((&result["error"], &result["notice"]), (&Value::Null, &Value::Null));
    let tunnel = first(&ide);
    assert_eq!((&tunnel["target"], &tunnel["status"]), (&json!("localhost:4000"), &json!("stopped")));
    assert!(ide.host.timers().is_empty());
}

#[test]
fn keep_url_is_ignored_for_cloudflare_and_auto_start_round_trips() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    update(&mut ide, r#""keepUrl":true,"autoStart":true"#);
    assert_eq!((&first(&ide)["keepUrl"], &first(&ide)["autoStart"]), (&json!(false), &json!(true)));
    update(&mut ide, r#""autoStart":false"#);
    assert_eq!(first(&ide)["autoStart"], false);
}

#[test]
fn output_follows_polls_and_stays_after_a_failure() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    assert_eq!(first(&ide)["output"], json!([]));
    let id = timer_id(&ide);
    ide.fire(&id);
    assert_eq!(first(&ide)["output"], json!(["started: cloudflared"]), "a poll with output refreshes the page");
    let posted = ide.posted().len();
    ide.fire(&id);
    assert_eq!(ide.posted().len(), posted, "nothing new, nothing posted");

    ide.advance(30_000);
    ide.fire(&id);
    let tunnel = first(&ide);
    assert_eq!(tunnel["status"], "failed");
    assert_eq!(tunnel["output"], json!(["started: cloudflared"]));
}

#[test]
fn an_unknown_tunnel_is_ignored() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    assert_eq!(ide.send(r#"{"op":"update","id":"t9","name":"x"}"#), Ok(()));
    assert!(ide.posted_op("update-result").is_empty());
    assert_eq!(first(&ide)["name"], "localhost:5173");
}

#[test]
fn a_restart_that_cannot_spawn_ends_failed_with_the_reason() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    // Permission to run cloudflared is withdrawn before the restart.
    let Ide { host, plugin } = ide;
    let mut ide = Ide { host: host.with_capabilities(&NO_PROCESS), plugin };
    let result = update(&mut ide, r#""target":"4000""#);
    assert_eq!(result["notice"], SETTINGS_CHANGED);
    let tunnel = first(&ide);
    assert_eq!(tunnel["status"], "failed");
    assert!(tunnel["reason"].as_str().unwrap().starts_with("cloudflared is not allowed"), "{tunnel}");
    assert!(ide.host.timers().is_empty());
    assert_eq!(ide.last_state()["providers"][0]["available"], false);
}
