//! Listening-port suggestions: the page's `detect` request and the forward-port pickers.

mod common;

use common::{Ide, ROOT};
use openidea_plugin::ProcessOutput;
use openidea_plugin::{Error, Event};
use serde_json::{Value, json};
use tunnel::messages::TOO_MANY;

const MACOS: &str = include_str!("fixtures/lsof-macos.txt");
const LSOF_ARGS: [&str; 5] = ["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcn"];

/// The ports of the macOS fixture, as the page gets them.
fn macos_ports() -> Value {
    json!([
        {"port": 5000, "process": "AirPlay Receiver"},
        {"port": 5173, "process": "node"},
        {"port": 7000, "process": "AirPlay Receiver"},
        {"port": 8080, "process": "java"},
        {"port": 9277, "process": "stable"},
        {"port": 55185, "process": "rapportd"},
    ])
}

/// An IDE whose `lsof` prints the macOS fixture.
fn ide_with_lsof() -> Ide {
    let ide = Ide::new();
    ide.lsof_prints(MACOS, 0);
    ide
}

/// How many poll timers run: one per started tunnel.
fn timers_len(ide: &Ide) -> usize {
    ide.host.timers().len()
}

#[test]
fn detect_posts_the_listening_ports_sorted_and_deduped() {
    let mut ide = ide_with_lsof();
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], macos_ports());
}

#[test]
fn detect_runs_lsof_once_in_the_project_root() {
    let mut ide = ide_with_lsof();
    ide.send(r#"{"op":"detect"}"#).unwrap();
    let runs = ide.host.process_runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].program, "lsof");
    assert_eq!(runs[0].args, LSOF_ARGS);
    assert_eq!(runs[0].cwd.as_deref(), Some(ROOT));

    // Later refreshes reuse the result.
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    assert_eq!(ide.host.process_runs().len(), 1);
    assert_eq!(ide.last_state()["detected"], macos_ports());
}

#[test]
fn nothing_is_detected_until_asked() {
    let mut ide = ide_with_lsof();
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], json!([]));
    assert!(ide.host.process_runs().is_empty());
}

#[test]
fn a_forwarded_port_is_no_longer_suggested() {
    let mut ide = ide_with_lsof();
    ide.send(r#"{"op":"detect"}"#).unwrap();
    ide.send(r#"{"op":"add","target":"localhost:5173","provider":"cloudflare"}"#).unwrap();
    let detected = ide.last_state()["detected"].clone();
    let ports: Vec<_> = detected.as_array().unwrap().iter().map(|p| p["port"].as_u64().unwrap()).collect();
    assert_eq!(ports, [5000, 7000, 8080, 9277, 55185]);
}

#[test]
fn refused_lsof_hides_suggestions_without_a_notification() {
    let mut ide = Ide::with_capabilities(&["project.read", "storage", "clipboard", "events", "process:cloudflared"]);
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], json!([]));
    assert!(ide.notifications().is_empty());
}

#[test]
fn failing_lsof_hides_suggestions_without_a_notification() {
    let mut ide = Ide::new();
    ide.host.on_process("lsof", |_, _| Err(Error::Failed("boom".into())));
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], json!([]));
    assert!(ide.notifications().is_empty());
}

#[test]
fn a_failed_detection_forgets_the_earlier_one() {
    let mut ide = ide_with_lsof();
    ide.send(r#"{"op":"detect"}"#).unwrap();
    ide.host.on_process("lsof", |_, _| Err(Error::Denied("process:lsof".into())));
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], json!([]));
}

#[test]
fn lsof_exiting_with_1_and_nothing_listening_is_an_empty_list() {
    let mut ide = Ide::new();
    ide.lsof_prints("", 1);
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], json!([]));
}

#[test]
fn lsof_output_is_used_whatever_the_exit_status() {
    let mut ide = Ide::new();
    ide.host.on_process("lsof", |_, _| {
        Ok(ProcessOutput { status: Some(1), stdout: "p1\ncnode\nn*:3000\n".into(), stderr: "can't stat".into() })
    });
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], json!([{"port": 3000, "process": "node"}]));
}

#[test]
fn forward_port_offers_the_listening_ports() {
    let mut ide = ide_with_lsof();
    assert_eq!(ide.forward_with(&["8080", "cloudflare"]), Ok(None));
    assert_eq!(timers_len(&ide), 1);
    assert_eq!(ide.last_state()["tunnels"][0]["target"], "localhost:8080");
    assert!(ide.errors().is_empty());
}

#[test]
fn forward_port_remembers_the_picked_port() {
    let mut ide = ide_with_lsof();
    ide.forward_with(&["5173", "cloudflare"]).unwrap();
    let remembered: Vec<_> = ide.host.storage().into_iter().filter(|(k, _)| k.starts_with("last-target:")).collect();
    assert_eq!(remembered.len(), 1);
    assert_eq!(remembered[0].1, "5173");
}

#[test]
fn enter_asks_for_a_port_or_url() {
    let mut ide = ide_with_lsof();
    assert_eq!(ide.forward_with(&["enter", "3000", "cloudflare"]), Ok(None));
    assert_eq!(ide.last_state()["tunnels"][0]["target"], "localhost:3000");
}

#[test]
fn dismissing_the_picker_starts_nothing() {
    let mut ide = ide_with_lsof();
    ide.host.answer_next_prompt(None);
    assert_eq!(ide.run("forward-port", None), Err(Error::Cancelled));
    assert_eq!(timers_len(&ide), 0);
}

#[test]
fn no_listening_ports_go_straight_to_the_input() {
    let mut ide = Ide::new();
    ide.lsof_prints("", 1);
    assert_eq!(ide.forward("4000"), Ok(None));
    assert_eq!(ide.last_state()["tunnels"][0]["target"], "localhost:4000");
}

#[test]
fn already_forwarded_ports_are_not_offered_again() {
    let mut ide = Ide::new();
    ide.lsof_prints("p1\ncnode\nn*:3000\n", 0);
    ide.send(r#"{"op":"add","target":"3000","provider":"cloudflare"}"#).unwrap();
    // Nothing left to suggest: the first prompt is the input.
    assert_eq!(ide.forward("4000"), Ok(None));
    assert_eq!(timers_len(&ide), 2);
}

#[test]
fn forward_port_without_lsof_keeps_the_input_flow() {
    let mut ide = Ide::with_capabilities(&["project.read", "storage", "clipboard", "events", "process:cloudflared"]);
    assert_eq!(ide.forward("5173"), Ok(None));
    assert_eq!(timers_len(&ide), 1);
    assert!(ide.notifications().is_empty());
}

#[test]
fn a_picked_port_over_the_limit_is_reported() {
    let mut ide = ide_with_lsof();
    for port in 3000..3008 {
        ide.send(&format!(r#"{{"op":"add","target":"{port}","provider":"cloudflare"}}"#)).unwrap();
    }
    assert_eq!(ide.forward_with(&["8080", "cloudflare"]), Ok(None));
    assert_eq!(ide.errors()[0].notification.body, TOO_MANY);
}

#[test]
fn closing_a_project_forgets_its_detected_ports() {
    let mut ide = ide_with_lsof();
    ide.send(r#"{"op":"detect"}"#).unwrap();
    ide.deliver(Event::ProjectClosed(ROOT.into()));
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], json!([]));
}
