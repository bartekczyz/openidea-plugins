//! Starting tunnels from the commands, through the mock IDE.

mod common;

use common::Ide;
use openidea_plugin::{Error, EventKind, NotificationLevel};
use tunnel::messages::{INVALID_TARGET, TOO_MANY};

fn only_timer(ide: &Ide) -> (String, u32) {
    let timers = ide.host.timers();
    assert_eq!(timers.len(), 1, "{timers:?}");
    timers.into_iter().next().unwrap()
}

#[test]
fn activate_subscribes_to_project_closed() {
    let ide = Ide::new();
    assert!(ide.host.subscriptions().contains(&EventKind::ProjectClosed));
}

#[test]
fn forward_port_starts_a_tunnel_and_polls_it() {
    let mut ide = Ide::new();
    assert_eq!(ide.forward("5173"), Ok(None));
    let (id, after) = only_timer(&ide);
    assert!(id.starts_with("poll:"), "{id}");
    assert_eq!(after, 1000);
    assert!(ide.notifications().is_empty());

    // The child is alive: polling keeps the timer going.
    ide.fire(&id);
    assert_eq!(ide.host.timers().get(&id), Some(&1000));
}

#[test]
fn every_project_gets_its_own_timer() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    ide.host.set_project_root(Some("/other"));
    ide.forward("3000").unwrap();
    assert_eq!(ide.host.timers().len(), 2);
}

#[test]
fn invalid_target_is_reported_to_the_caller() {
    let mut ide = Ide::new();
    assert_eq!(ide.forward_with(&["abc"]), Err(Error::Invalid(INVALID_TARGET.into())));
    assert!(ide.host.timers().is_empty());
}

#[test]
fn cancelled_prompt_is_cancelled() {
    let mut ide = Ide::new();
    ide.host.answer_next_prompt(None);
    assert_eq!(ide.run("forward-port", None), Err(Error::Cancelled));
    assert!(ide.host.timers().is_empty());
}

#[test]
fn ninth_tunnel_is_refused_with_a_notification() {
    let mut ide = Ide::new();
    for port in 3000..3008 {
        ide.forward(&port.to_string()).unwrap();
    }
    let before = ide.host.timers();
    assert_eq!(ide.forward("4000"), Ok(None));
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].notification.title, "Couldn't share localhost:4000");
    assert_eq!(errors[0].notification.body, TOO_MANY);
    assert!(errors[0].actions.is_empty());
    assert_eq!(ide.host.timers(), before);
}

#[test]
fn refused_permission_offers_to_open_permissions() {
    let mut ide = Ide::with_capabilities(&["project.read", "storage", "clipboard", "events"]);
    assert_eq!(ide.forward("5173"), Ok(None));
    assert!(ide.host.timers().is_empty());
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    let n = &errors[0];
    assert_eq!(n.notification.level, NotificationLevel::Error);
    assert!(n.notification.body.starts_with("cloudflared is not allowed"), "{}", n.notification.body);
    let commands: Vec<&str> = n.actions.iter().map(|a| a.command.as_str()).collect();
    assert_eq!(commands, ["open-permissions"]);

    assert_eq!(ide.host.opened_permissions(), 0);
    assert_eq!(ide.run("open-permissions", None), Ok(None));
    assert_eq!(ide.host.opened_permissions(), 1);
}

#[test]
fn ingress_config_triggers_a_warning() {
    let mut ide = Ide::with_capabilities(&[
        "project.read",
        "storage",
        "clipboard",
        "events",
        "process:cloudflared",
        "fs.read:/etc/cloudflared",
    ]);
    ide.host.add_external_file("/etc/cloudflared/config.yml", "tunnel: x\ningress:\n  - service: http_status:404\n");
    ide.forward("5173").unwrap();
    let warnings: Vec<_> =
        ide.notifications().into_iter().filter(|n| n.notification.level == NotificationLevel::Warning).collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].notification.title, "cloudflared config may override this tunnel");
    assert!(warnings[0].notification.body.starts_with("/etc/cloudflared/config.yml has ingress rules"));
    assert_eq!(ide.host.timers().len(), 1);
}

fn last_targets(ide: &Ide) -> Vec<String> {
    ide.host.storage().into_iter().filter(|(k, _)| k.starts_with("last-target:")).map(|(_, v)| v).collect()
}

#[test]
fn the_last_target_is_remembered_per_project() {
    let mut ide = Ide::new();
    ide.forward(" 5173 ").unwrap();
    assert_eq!(last_targets(&ide), ["5173"]);
    ide.forward("3000").unwrap();
    assert_eq!(last_targets(&ide), ["3000"]);
    ide.host.set_project_root(Some("/other"));
    ide.forward("8080").unwrap();
    let mut all = last_targets(&ide);
    all.sort();
    assert_eq!(all, ["3000", "8080"]);
}

#[test]
fn a_refused_start_or_bad_input_remembers_nothing() {
    let mut ide =
        Ide::with_capabilities(&["project.read", "storage", "clipboard", "events", "fs.read:/etc/cloudflared"]);
    ide.host.add_external_file("/etc/cloudflared/config.yml", "ingress:\n  - service: x\n");
    let _ = ide.forward_with(&["abc"]);
    ide.forward("5173").unwrap();
    assert!(last_targets(&ide).is_empty());
    // The config warning is for tunnels that started.
    assert!(ide.notifications().iter().all(|n| n.notification.level == NotificationLevel::Error));
}
