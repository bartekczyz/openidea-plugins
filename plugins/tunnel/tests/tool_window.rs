//! The Tunnels tool window: its page's requests, the state pushed back, the status bar
//! item and the commands behind it, through the mock IDE.

mod common;

use common::{Ide, ROOT, VIEW};
use openidea_plugin::views::{ViewEvent, Views};
use openidea_plugin::{Error, Event, StatusMenuEntry};
use serde_json::{Value, json};
use tunnel::messages::{INVALID_TARGET, NO_TUNNEL};

const ADD_5173: &str = r#"{"op":"add","target":"5173","provider":"cloudflare"}"#;
const NO_PROCESS: [&str; 4] = ["project.read", "storage", "clipboard", "events"];

fn tunnels(state: &Value) -> Vec<Value> {
    state["tunnels"].as_array().expect("tunnels").clone()
}

fn statuses(ide: &Ide) -> Vec<String> {
    statuses_of(&ide.last_state())
}

fn stored(ide: &Ide, prefix: &str) -> Vec<String> {
    ide.host.storage().into_iter().filter(|(k, _)| k.starts_with(prefix)).map(|(_, v)| v).collect()
}

#[test]
fn snapshot_posts_the_window_state() {
    let mut ide = Ide::new();
    assert_eq!(ide.send(r#"{"op":"snapshot"}"#), Ok(()));
    assert_eq!(
        ide.last_state(),
        json!({
            "op": "state",
            "project": ROOT,
            "window": true,
            "tunnels": [],
            "providers": [{
                "id": "cloudflare",
                "name": "Cloudflare",
                "note": "Anyone with this link can open it.",
                "summary": "Free, no account. A new random URL each start.",
                "available": true,
                "reason": null,
                "fixes": [],
                "visibilities": ["Public"],
                "keepsUrl": false,
            }, {
                "id": "devtunnel",
                "name": "Dev Tunnels",
                "note": "Private, organization or public link; needs a Microsoft or GitHub sign-in",
                "summary": "Sign in with Microsoft or GitHub. Can keep its URL.",
                "available": true,
                "reason": null,
                "fixes": [],
                "visibilities": ["Private", "Tenant", "Public"],
                "keepsUrl": true,
            }, {
                "id": "tailscale",
                "name": "Tailscale",
                "note": "Tailnet or public (Funnel) link; needs Tailscale running",
                "summary": "Uses your tailnet; Funnel makes it public.",
                "available": true,
                "reason": null,
                "fixes": [],
                "visibilities": ["Tailnet", "Public"],
                "keepsUrl": true,
            }],
            "lastProvider": "cloudflare",
            "detected": [],
        })
    );
}

#[test]
fn add_starts_a_tunnel_and_replies() {
    let mut ide = Ide::new();
    assert_eq!(ide.send(ADD_5173), Ok(()));
    let posted = ide.posted();
    assert_eq!(posted.len(), 2, "{posted:?}");
    assert_eq!(posted[0], json!({"op": "add-result", "project": ROOT, "error": null}));
    assert_eq!(
        tunnels(&posted[1]),
        [json!({
            "id": "t1",
            "name": "localhost:5173",
            "target": "localhost:5173",
            "provider": "cloudflare",
            "providerName": "Cloudflare",
            "visibility": "Public",
            "visibilityId": "public",
            "keepUrl": false,
            "autoStart": false,
            "status": "starting",
            "url": null,
            "reason": "Waiting for cloudflared...",
            "output": [],
        })]
    );
    assert_eq!(ide.host.timers().len(), 1);
    assert_eq!(stored(&ide, "last-provider:"), ["cloudflare"]);
    assert_eq!(stored(&ide, "last-target:"), ["5173"]);
}

#[test]
fn an_invalid_add_replies_with_the_error_and_starts_nothing() {
    let mut ide = Ide::new();
    ide.send(r#"{"op":"add","target":"abc","provider":"cloudflare"}"#).unwrap();
    ide.send(r#"{"op":"add","target":"5173","provider":"ngrok"}"#).unwrap();
    let errors: Vec<Value> = ide.posted_op("add-result").into_iter().map(|m| m["error"].clone()).collect();
    assert_eq!(errors, [json!(INVALID_TARGET), json!("Choose a tunnel provider.")]);
    assert!(ide.host.timers().is_empty());
    assert!(ide.host.process_runs().is_empty());
    assert!(tunnels(&ide.last_state()).is_empty());
    assert!(stored(&ide, "last-").is_empty());
}

#[test]
fn a_refused_capability_makes_the_provider_unavailable_with_a_fix() {
    let mut ide = Ide::with_capabilities(&NO_PROCESS);
    ide.send(ADD_5173).unwrap();
    let error = ide.posted_op("add-result")[0]["error"].as_str().unwrap().to_owned();
    assert!(error.starts_with("cloudflared is not allowed"), "{error}");
    let provider = &ide.last_state()["providers"][0];
    assert_eq!(provider["available"], false);
    assert_eq!(provider["reason"], json!(error));
    assert_eq!(provider["fixes"], json!(["permissions"]));
    assert!(tunnels(&ide.last_state()).is_empty());

    ide.send(r#"{"op":"fix","provider":"cloudflare","fix":"permissions"}"#).unwrap();
    assert_eq!(ide.host.opened_permissions(), 1);
    assert_eq!(ide.last_state()["providers"][0]["available"], true, "the next add tries again");
    ide.send(r#"{"op":"fix","provider":"cloudflare","fix":"install"}"#).unwrap();
    assert_eq!(
        ide.host.opened_urls(),
        ["https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/"]
    );
}

#[test]
fn stop_start_and_remove_a_tunnel() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();

    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    assert_eq!(statuses(&ide), ["stopped"]);
    assert_eq!(tunnels(&ide.last_state())[0]["reason"], "Not forwarded");
    assert!(ide.host.timers().is_empty());

    // Start again in place: the same id, polled again.
    ide.send(r#"{"op":"start","id":"t1"}"#).unwrap();
    let state = ide.last_state();
    assert_eq!((tunnels(&state).len(), &tunnels(&state)[0]["id"]), (1, &json!("t1")));
    assert_eq!(statuses(&ide), ["starting"]);
    assert_eq!(ide.host.timers().len(), 1);

    ide.send(r#"{"op":"remove","id":"t1"}"#).unwrap();
    assert!(tunnels(&ide.last_state()).is_empty());
    assert!(ide.host.timers().is_empty());
}

#[test]
fn requests_for_an_unknown_tunnel_are_ignored_and_refresh() {
    let mut ide = Ide::new();
    for op in ["stop", "start", "remove", "copy", "open"] {
        let before = ide.posted_op("state").len();
        assert_eq!(ide.send(&format!(r#"{{"op":"{op}","id":"t9"}}"#)), Ok(()), "{op}");
        assert_eq!(ide.posted_op("state").len(), before + 1, "{op}");
    }
}

#[test]
fn starting_an_active_tunnel_is_ignored() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    assert_eq!(ide.send(r#"{"op":"start","id":"t1"}"#), Ok(()));
    assert_eq!(statuses(&ide), ["starting"]);
    assert!(ide.errors().is_empty());
}

#[test]
fn copy_and_open_need_a_live_tunnel() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    assert_eq!(ide.send(r#"{"op":"copy","id":"t1"}"#), Ok(()));
    assert_eq!(ide.send(r#"{"op":"open","id":"t1"}"#), Ok(()));
    assert_eq!(ide.host.clipboard(), None);
    assert!(ide.host.opened_urls().is_empty());
}

#[test]
fn stop_all_stops_the_project() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    ide.send(r#"{"op":"add","target":"3000","provider":"cloudflare"}"#).unwrap();
    ide.send(r#"{"op":"stop-all"}"#).unwrap();
    assert_eq!(statuses(&ide), ["stopped", "stopped"]);
    assert!(ide.host.timers().is_empty());
}

#[test]
fn the_status_item_lists_active_tunnels_and_goes_away_at_zero() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    let item = ide.host.status_items().remove(VIEW).expect("status item");
    assert_eq!(item.text, "1 tunnel");
    assert_eq!(item.command.as_deref(), Some("show"));
    let menu = ide.host.status_menu(VIEW);
    assert_eq!(menu[0], StatusMenuEntry::Header("localhost:5173".into()));
    assert_eq!(menu[1], StatusMenuEntry::action("Stop", "stop").with_argument("t1"));
    assert_eq!(menu[2], StatusMenuEntry::Separator);
    // Starting is not live: no badge yet.
    assert!(ide.host.view_badges().is_empty());

    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    assert!(!ide.host.status_items().contains_key(VIEW));
}

#[test]
fn the_stop_and_show_commands() {
    let mut ide = Ide::new();
    ide.forward("5173").unwrap();
    assert_eq!(statuses(&ide), ["starting"], "a command refreshes the window");
    assert_eq!(ide.run("stop", Some("t1")), Ok(None));
    assert_eq!(statuses(&ide), ["stopped"]);
    assert!(ide.host.timers().is_empty());
    assert_eq!(ide.run("stop", Some("t9")), Err(Error::NotFound(NO_TUNNEL.into())));
    assert_eq!(ide.run("stop", None), Err(Error::NotFound(NO_TUNNEL.into())));

    assert_eq!(ide.run("show", None), Ok(None));
    assert_eq!(ide.host.revealed_views(), [VIEW]);
}

#[test]
fn unknown_ops_and_malformed_messages_are_ignored() {
    let mut ide = Ide::new();
    for text in [r#"{"op":"detected"}"#, "not json", r#"{"id":"t1"}"#] {
        assert_eq!(ide.send(text), Ok(()), "{text}");
    }
    assert!(ide.posted().is_empty());
}

#[test]
fn other_views_and_events_are_not_handled() {
    let mut ide = Ide::new();
    let ctx = ide.ctx();
    let other = ide.plugin.handle("other", ViewEvent::Message(r#"{"op":"snapshot"}"#.into()), &ctx);
    assert!(matches!(other, Err(Error::NotFound(_))));
    assert!(matches!(ide.plugin.render("other", None, &ctx), Err(Error::NotFound(_))));
    assert!(ide.plugin.render(VIEW, None, &ctx).is_ok());
    assert!(ide.posted().is_empty());
}

#[test]
fn each_window_sees_only_its_project() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    ide.host.set_project_root(Some("/other"));
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    let state = ide.last_state();
    assert_eq!((state["project"].clone(), tunnels(&state)), (json!("/other"), vec![]));
    assert!(!ide.host.status_items().contains_key(VIEW));

    ide.send(r#"{"op":"add","target":"3000","provider":"cloudflare"}"#).unwrap();
    let names: Vec<Value> = tunnels(&ide.last_state()).iter().map(|t| t["name"].clone()).collect();
    assert_eq!(names, [json!("localhost:3000")]);
}

#[test]
fn closing_the_project_posts_its_stopped_tunnels() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    ide.deliver(Event::ProjectClosed(ROOT.into()));
    let state = ide.last_state();
    assert_eq!((&state["project"], &state["window"]), (&json!(ROOT), &json!(false)));
    assert_eq!(statuses(&ide), ["stopped"]);
}

#[test]
fn after_a_project_closes_its_window_shows_what_it_shows_now() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    let timer = ide.host.timers().into_keys().next().unwrap();
    // The window stays open on another project; the event has no window.
    ide.deliver(Event::ProjectClosed(ROOT.into()));
    assert!(ide.host.status_items().contains_key(VIEW), "only a call with the window can clear it");
    ide.host.set_project_root(Some("/next"));

    ide.fire(&timer);
    assert!(ide.host.timers().is_empty(), "the stopped tunnel is not polled again");
    let state = ide.last_state();
    assert_eq!((&state["project"], &state["window"]), (&json!("/next"), &json!(true)));
    assert!(!ide.host.status_items().contains_key(VIEW));
    assert!(ide.host.view_badges().is_empty());
}

#[test]
fn a_poll_refreshes_the_window_only_when_something_changed() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    let timer = ide.host.timers().into_keys().next().unwrap();
    let before = ide.posted().len();
    ide.fire(&timer);
    assert_eq!(ide.posted().len(), before + 1, "the child's first line is new output");
    ide.fire(&timer);
    assert_eq!(ide.posted().len(), before + 1, "still starting, nothing new: nothing to post");

    ide.advance(30_000);
    ide.fire(&timer);
    assert_eq!(statuses(&ide), ["failed"]);
    let reason = tunnels(&ide.last_state())[0]["reason"].as_str().unwrap().to_owned();
    assert!(reason.contains("printed no URL"), "{reason}");
}

#[test]
fn a_snapshot_tries_unavailable_providers_again() {
    let mut ide = Ide::with_capabilities(&NO_PROCESS);
    ide.send(ADD_5173).unwrap();
    assert_eq!(ide.last_state()["providers"][0]["available"], false);
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    assert_eq!(ide.last_state()["providers"][0]["available"], true);
}

#[test]
fn a_window_acts_only_on_its_own_tunnels() {
    let mut ide = Ide::new();
    ide.send(ADD_5173).unwrap();
    ide.host.set_project_root(Some("/other"));
    for op in ["stop", "remove"] {
        assert_eq!(ide.send(&format!(r#"{{"op":"{op}","id":"t1"}}"#)), Ok(()), "{op}");
    }
    assert_eq!(ide.run("stop", Some("t1")), Err(Error::NotFound(NO_TUNNEL.into())));
    assert_eq!(ide.host.timers().len(), 1, "t1 still runs");
    ide.host.set_project_root(Some(ROOT));
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    assert_eq!(statuses(&ide), ["starting"]);
}

#[test]
fn an_add_that_cannot_be_polled_fails() {
    let mut ide = Ide::new();
    for n in 0..16 {
        openidea_plugin::host::schedule(&format!("other:{n}"), 1000).unwrap();
    }
    ide.send(ADD_5173).unwrap();
    let error = ide.posted_op("add-result")[0]["error"].as_str().unwrap().to_owned();
    assert!(error.contains("at most 16 timers"), "{error}");
    assert_eq!(statuses(&ide), ["stopped"]);
    assert!(stored(&ide, "last-").is_empty());
}

#[test]
fn a_change_reaped_from_another_window_is_shown_by_the_tunnels_own_timer() {
    let mut ide = Ide::new();
    for port in 3000..3008 {
        ide.send(&format!(r#"{{"op":"add","target":"{port}","provider":"cloudflare"}}"#)).unwrap();
    }
    let timers: Vec<String> = ide.host.timers().into_keys().collect();
    let root_states = |ide: &Ide| ide.posted_op("state").into_iter().filter(|s| s["project"] == ROOT).count();
    let before = root_states(&ide);
    ide.advance(30_000);
    ide.host.set_project_root(Some("/other"));
    ide.send(ADD_5173).unwrap();
    assert_eq!(statuses(&ide), ["starting"]);
    assert_eq!(root_states(&ide), before, "this window's page would ignore them");
    assert_eq!(ide.host.timers().len(), 9, "the reaped tunnels' timers are kept");

    // Their timers fire in their own window: it shows the change once, then stops polling.
    ide.host.set_project_root(Some(ROOT));
    let before = ide.posted_op("state").len();
    ide.fire(&timers[0]);
    assert_eq!(ide.posted_op("state").len(), before + 1);
    assert_eq!(statuses(&ide), ["failed"; 8]);
    assert_eq!(ide.host.timers().len(), 8);
}

fn statuses_of(state: &Value) -> Vec<String> {
    tunnels(state).iter().map(|t| t["status"].as_str().unwrap().to_owned()).collect()
}
