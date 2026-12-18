//! Listening-port suggestions: the page's `detect` request and the forward-port pickers.

mod common;

use common::{Ide, ROOT};
use openidea_plugin::ProcessOutput;
use openidea_plugin::{Error, Event};
use serde_json::{Value, json};
use tunnel::messages::TOO_MANY;

const MACOS: &str = include_str!("fixtures/lsof-macos.txt");
const MACOS_CWD: &str = include_str!("fixtures/lsof-cwd-macos.txt");
const LSOF_ARGS: [&str; 5] = ["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcn"];
const PS_ARGS: [&str; 4] = ["-o", "pid=,etime=", "-p", "970,1278,2028,4101,5120"];
const CWD_ARGS: [&str; 7] = ["-a", "-p", "970,1278,2028,4101,5120", "-d", "cwd", "-F", "pn"];

/// A port as the page gets it.
fn port(port: u16, process: &str, folder: Option<&str>, label: &str, in_project: bool, hidden: bool) -> Value {
    json!({"port": port, "process": process, "folder": folder, "label": label, "inProject": in_project, "hidden": hidden, "uptime": null})
}

/// The ports of the macOS fixtures, ranked as the page gets them: the project's node first,
/// then the other visible ones newest first, then the daemons running in `/`.
fn macos_ports() -> Value {
    let stable = "/Users/dev/Library/Application Support/Stable";
    json!([
        port(5173, "node", Some("/project/web"), "web/", true, false),
        port(8080, "java", Some("/Users/dev/other"), "~/other", false, false),
        port(9277, "stable", Some(stable), "~/Library/Application Support/Stable", false, false),
        port(5000, "AirPlay Receiver", Some("/"), "/", false, true),
        port(7000, "AirPlay Receiver", Some("/"), "/", false, true),
        port(55185, "rapportd", Some("/"), "/", false, true),
    ])
}

/// Whether these `lsof` arguments ask for working directories.
fn asks_for_cwds(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "cwd")
}

/// An `lsof` that exited with 0 printing `stdout`.
fn printed(stdout: &str) -> Result<ProcessOutput, Error> {
    Ok(ProcessOutput { status: Some(0), stdout: stdout.into(), stderr: String::new() })
}

/// An IDE whose `lsof` prints the macOS fixtures: the listening ports, then their folders.
fn ide_with_lsof() -> Ide {
    let ide = Ide::new();
    ide.host.on_process("lsof", |args, _| printed(if asks_for_cwds(args) { MACOS_CWD } else { MACOS }));
    ide
}

/// Capabilities of the default IDE plus `process:ps`.
const WITH_PS: [&str; 9] = [
    "project.read",
    "storage",
    "clipboard",
    "events",
    "net:localhost",
    "net:127.0.0.1",
    "process:cloudflared",
    "process:lsof",
    "process:ps",
];

/// Elapsed times `ps` prints for the macOS fixture's processes: the java server (5120) has
/// run longest, the project's node (4101) for 2h 5m, the stable app (1278) for 1 minute.
const PS_MACOS: &str =
    "  970       05:00\n 1278       01:00\n 2028       10:00\n 4101    02:05:00\n 5120  2-00:00:00\n";

/// An IDE allowed to run `ps`, whose `lsof` prints the macOS fixtures and `ps` prints `ps_output`.
fn ide_with_ps(ps_output: Result<ProcessOutput, Error>) -> Ide {
    let ide = Ide::with_capabilities(&WITH_PS);
    ide.host.on_process("lsof", |args, _| printed(if asks_for_cwds(args) { MACOS_CWD } else { MACOS }));
    ide.host.on_process("ps", move |_, _| ps_output.clone());
    ide
}

/// The `uptime` of each detected port, in order.
fn uptimes(ide: &Ide) -> Vec<Value> {
    let detected = ide.last_state()["detected"].clone();
    detected.as_array().unwrap().iter().map(|p| p["uptime"].clone()).collect()
}

/// The ports the page got, in order.
fn detected_ports(ide: &Ide) -> Vec<u64> {
    let detected = ide.last_state()["detected"].clone();
    detected.as_array().unwrap().iter().map(|p| p["port"].as_u64().unwrap()).collect()
}

/// How many poll timers run: one per started tunnel.
fn timers_len(ide: &Ide) -> usize {
    ide.host.timers().len()
}

#[test]
fn detect_posts_the_listening_ports_ranked_with_their_folders() {
    let mut ide = ide_with_lsof();
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], macos_ports());
}

#[test]
fn detect_runs_lsof_for_the_ports_then_their_folders_in_the_project_root() {
    let mut ide = ide_with_lsof();
    ide.send(r#"{"op":"detect"}"#).unwrap();
    let runs = ide.host.process_runs();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].program, "lsof");
    assert_eq!(runs[0].args, LSOF_ARGS);
    assert_eq!(runs[0].cwd.as_deref(), Some(ROOT));
    assert_eq!(runs[1].program, "lsof");
    assert_eq!(runs[1].args, CWD_ARGS);
    assert_eq!(runs[1].cwd.as_deref(), Some(ROOT));

    // Later refreshes reuse the result.
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    assert_eq!(ide.host.process_runs().len(), 2);
    assert_eq!(ide.last_state()["detected"], macos_ports());
}

#[test]
fn no_listening_ports_skip_the_folder_lookup() {
    let mut ide = Ide::new();
    ide.lsof_prints("", 1);
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.host.process_runs().len(), 1);
}

#[test]
fn a_failed_folder_lookup_still_posts_the_ports() {
    let mut ide = Ide::new();
    ide.host.on_process(
        "lsof",
        |args, _| {
            if asks_for_cwds(args) { Err(Error::Failed("boom".into())) } else { printed(MACOS) }
        },
    );
    ide.send(r#"{"op":"detect"}"#).unwrap();
    let detected = ide.last_state()["detected"].clone();
    // Without folders nothing is in the project or hidden: newest (highest pid) first.
    assert_eq!(detected[0], port(8080, "java", None, "", false, false));
    assert_eq!(detected_ports(&ide), [8080, 5173, 5000, 7000, 9277, 55185]);
    assert!(ide.notifications().is_empty());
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
    assert_eq!(detected_ports(&ide), [8080, 9277, 5000, 7000, 55185]);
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
    ide.host.on_process("lsof", |args, _| {
        let stdout = if asks_for_cwds(args) { "p1\nfcwd\nn/project\n" } else { "p1\ncnode\nn*:3000\n" };
        Ok(ProcessOutput { status: Some(1), stdout: stdout.into(), stderr: "can't stat".into() })
    });
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], json!([port(3000, "node", Some("/project"), ".", true, false)]));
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
fn forward_port_does_not_offer_hidden_ports() {
    let mut ide = ide_with_lsof();
    // The mock refuses a key that is not one of the picker's items.
    let picked = ide.forward_with(&["5000", "cloudflare"]);
    assert_eq!(picked, Err(Error::Invalid(r#""5000" is not one of the items"#.into())));
    assert_eq!(timers_len(&ide), 0);
}

#[test]
fn only_hidden_ports_go_straight_to_the_input() {
    let mut ide = Ide::new();
    ide.host.on_process("lsof", |args, _| {
        printed(if asks_for_cwds(args) { "p1\nfcwd\nn/\n" } else { "p1\ncrapportd\nn*:55185\n" })
    });
    assert_eq!(ide.forward("4000"), Ok(None));
    assert_eq!(ide.last_state()["tunnels"][0]["target"], "localhost:4000");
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

#[test]
fn allowed_ps_adds_uptimes_and_ranks_by_them() {
    let mut ide = ide_with_ps(printed(PS_MACOS));
    ide.send(r#"{"op":"detect"}"#).unwrap();
    // The project's node first, then the others, shortest running first: stable (1m), java (2d),
    // then the hidden ones.
    assert_eq!(detected_ports(&ide), [5173, 9277, 8080, 55185, 5000, 7000]);
    assert_eq!(uptimes(&ide), [json!("2h 5m"), json!("1m"), json!("2d"), json!("5m"), json!("10m"), json!("10m")]);
    let runs = ide.host.process_runs();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[2].program, "ps");
    assert_eq!(runs[2].args, PS_ARGS);
    assert_eq!(runs[2].cwd.as_deref(), Some(ROOT));
}

#[test]
fn ps_without_the_capability_changes_nothing() {
    let mut ide = ide_with_lsof();
    ide.host.on_process("ps", |_, _| printed(PS_MACOS));
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], macos_ports());
    assert!(ide.notifications().is_empty());
}

#[test]
fn failing_ps_still_posts_the_ports_without_uptimes() {
    let mut ide = ide_with_ps(Err(Error::Failed("boom".into())));
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(ide.last_state()["detected"], macos_ports());
    assert!(ide.notifications().is_empty());
}

#[test]
fn ps_output_is_used_whatever_the_exit_status() {
    let mut ide = ide_with_ps(Ok(ProcessOutput { status: Some(1), stdout: PS_MACOS.into(), stderr: "gone".into() }));
    ide.send(r#"{"op":"detect"}"#).unwrap();
    assert_eq!(uptimes(&ide)[0], json!("2h 5m"));
}
