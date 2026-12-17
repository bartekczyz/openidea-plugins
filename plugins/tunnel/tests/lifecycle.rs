//! Polling, stopping and retrying tunnels, and the commands behind notification buttons.

mod common;

use common::{Ide, ROOT};
use openidea_plugin::{Error, Event};
use tunnel::messages::NO_TUNNEL;

fn timer_id(ide: &Ide) -> String {
    ide.host.timers().into_keys().next().expect("a pending timer")
}

#[test]
fn stop_all_cancels_the_timer() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    let id = timer_id(&ide);
    assert_eq!(ide.run("stop-all", None), Ok(Some("Stopped 1 tunnel.".into())));
    assert!(ide.host.timers().is_empty());
    // A stale fire does nothing.
    ide.deliver(Event::Timer(id));
    assert!(ide.host.timers().is_empty());
    assert_eq!(ide.run("stop-all", None), Ok(Some("No tunnels are running.".into())));
}

#[test]
fn stop_all_pluralises() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    ide.forward("3000").unwrap();
    assert_eq!(ide.run("stop-all", None), Ok(Some("Stopped 2 tunnels.".into())));
}

#[test]
fn stop_all_needs_a_project() {
    let mut ide = Ide::new();
    ide.host.set_project_root(None);
    assert!(matches!(ide.run("stop-all", None), Err(Error::Invalid(_))));
    assert!(matches!(ide.forward("5173"), Err(Error::Invalid(_))));
}

#[test]
fn project_closed_stops_tunnels_and_their_timers_fire_once_more() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    let id = timer_id(&ide);
    ide.deliver(Event::ProjectClosed(ROOT.into()));
    assert_eq!(timer_ids(&ide), [id.as_str()], "kept for the last refresh of its window");
    ide.fire(&id);
    assert!(ide.host.timers().is_empty(), "a stopped tunnel is not polled again");
    assert!(ide.notifications().is_empty());
    assert_eq!(ide.run("stop-all", None), Ok(Some("No tunnels are running.".into())));
}

#[test]
fn closing_another_project_keeps_the_timer() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    ide.deliver(Event::ProjectClosed("/elsewhere".into()));
    assert_eq!(ide.host.timers().len(), 1);
}

#[test]
fn unrelated_timers_are_ignored() {
    let mut ide = Ide::new();
    ide.deliver(Event::Timer("other".into()));
    ide.deliver(Event::Timer("poll:0000000000000000".into()));
    assert!(ide.host.timers().is_empty());
    assert!(ide.notifications().is_empty());
}

#[test]
fn a_tunnel_without_a_url_fails_after_the_timeout_and_can_be_retried() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    let id = timer_id(&ide);

    ide.advance(30_000);
    ide.fire(&id);
    assert!(ide.host.timers().is_empty(), "nothing left to poll");
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].notification.title, "Couldn't share localhost:5173");
    assert_eq!(errors[0].notification.body, "cloudflared printed no URL within 30 seconds.");
    let retry = &errors[0].actions[0];
    assert_eq!((retry.label.as_str(), retry.command.as_str()), ("Retry", "retry"));

    assert_eq!(ide.run(&retry.command, retry.argument.as_deref()), Ok(None));
    assert_eq!(ide.host.timers().len(), 1);
    // The same tunnel runs again: it can't be retried twice.
    assert!(matches!(ide.run("retry", retry.argument.as_deref()), Err(Error::Invalid(_))));
}

#[test]
fn retrying_a_running_tunnel_is_refused() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    assert!(matches!(ide.run("retry", Some("t1")), Err(Error::Invalid(_))));
}

#[test]
fn unknown_tunnels_are_not_found() {
    let mut ide = Ide::new();
    for command in ["copy-url", "open-url", "retry"] {
        assert_eq!(ide.run(command, Some("t99")), Err(Error::NotFound(NO_TUNNEL.into())), "{command}");
        assert_eq!(ide.run(command, None), Err(Error::NotFound(NO_TUNNEL.into())), "{command}");
    }
    assert!(ide.host.clipboard().is_none());
    assert!(ide.host.opened_urls().is_empty());
}

#[test]
fn a_tunnel_without_a_url_has_nothing_to_copy() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    assert_eq!(ide.run("copy-url", Some("t1")), Err(Error::NotFound(NO_TUNNEL.into())));
}

#[test]
fn install_cli_opens_the_install_page() {
    let mut ide = Ide::new();
    assert_eq!(ide.run("install-cli", Some("cloudflare")), Ok(None));
    let urls = ide.host.opened_urls();
    assert_eq!(urls.len(), 1);
    assert!(urls[0].starts_with("https://developers.cloudflare.com/"), "{urls:?}");
}

#[test]
fn unknown_command_is_an_error() {
    let mut ide = Ide::new();
    assert_eq!(ide.run("nope", None), Err(Error::Failed("unknown command nope".into())));
}

fn timer_ids(ide: &Ide) -> Vec<String> {
    ide.host.timers().into_keys().collect()
}

#[test]
fn every_tunnel_has_its_own_timer() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    ide.forward("3000").unwrap();
    let ids = timer_ids(&ide);
    assert_eq!(ids.len(), 2);
    assert!(ids[0].ends_with(":t1") && ids[1].ends_with(":t2"), "{ids:?}");
    assert_eq!(ids[0].split(':').nth(1), ids[1].split(':').nth(1), "same project, same hash");

    // Firing one re-schedules that one only.
    ide.fire(&ids[0]);
    assert_eq!(timer_ids(&ide), ids);
}

#[test]
fn a_failed_tunnel_does_not_stop_the_polling_of_another() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    ide.advance(20_000);
    ide.forward("3000").unwrap();
    let ids = timer_ids(&ide);
    ide.advance(10_000);
    ide.fire(&ids[0]);
    assert_eq!(timer_ids(&ide), [ids[1].clone()]);
    assert_eq!(ide.errors().len(), 1);
}

#[test]
fn stop_all_cancels_every_timer_of_the_project() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    ide.forward("3000").unwrap();
    ide.host.set_project_root(Some("/other"));
    ide.forward("8080").unwrap();
    ide.host.set_project_root(Some(ROOT));
    ide.run("stop-all", None).unwrap();
    let left = timer_ids(&ide);
    assert_eq!(left.len(), 1);
    assert!(left[0].ends_with(":t3"), "{left:?}");
}

#[test]
fn project_close_keeps_polling_only_the_other_projects() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    ide.forward("3000").unwrap();
    ide.host.set_project_root(Some("/other"));
    ide.forward("8080").unwrap();
    ide.deliver(Event::ProjectClosed(ROOT.into()));
    for id in timer_ids(&ide) {
        ide.fire(&id);
    }
    let left = timer_ids(&ide);
    assert_eq!(left.len(), 1);
    assert!(left[0].ends_with(":t3"), "{left:?}");
}

#[test]
fn a_timer_of_an_unknown_tunnel_is_ignored() {
    let mut ide = Ide::new();
    ide.deliver(Event::Timer("poll:0000000000000000:t9".into()));
    assert!(ide.host.timers().is_empty());
    assert!(ide.notifications().is_empty());
}

#[test]
fn a_full_house_is_reaped_before_refusing() {
    let mut ide = Ide::new();
    for port in 3000..3008 {
        ide.forward(&port.to_string()).unwrap();
    }
    // None printed a URL: they all time out when polled.
    ide.advance(30_000);
    assert_eq!(ide.forward("4000"), Ok(None));
    let titles: Vec<String> = ide.errors().into_iter().map(|n| n.notification.title).collect();
    assert_eq!(titles.len(), 8, "{titles:?}");
    assert!(titles.iter().all(|t| t.starts_with("Couldn't share localhost:30")));
    let left = timer_ids(&ide);
    assert_eq!(left.len(), 1, "only the new tunnel is polled: {left:?}");
    assert!(left[0].ends_with(":t9"));
}
