//! Forwarding with Dev Tunnels from the command, through the mock IDE. Mock children never
//! exit, so setup sequencing is covered by the supervisor's unit tests.

mod common;

use common::{Ide, ROOT};
use openidea_plugin::host::storage;
use openidea_plugin::{Error, NotificationAction, ProcessOutput};
use serde_json::{Value, json};
use tunnel::messages::{LOCAL_ONLY, SETTINGS_CHANGED, SIGN_IN_BUSY, SIGN_IN_FIRST, SIGN_IN_TIMEOUT};

// Reconstructed from Microsoft docs (see the devtunnel unit tests for the source).
const SIGNED_IN: &str = include_str!("fixtures/devtunnel-user-show.json");
const SIGNED_OUT: &str = include_str!("fixtures/devtunnel-user-show-signed-out.json");
const CAPABILITIES: [&str; 5] = ["project.read", "storage", "clipboard", "events", "process:devtunnel"];
const LOGIN_TIMER: &str = "devtunnel:login";
const DELETE_TIMER: &str = "devtunnel:delete";

/// An IDE where `devtunnel user show` prints `user_show`.
fn ide(user_show: &'static str) -> Ide {
    let ide = Ide::with_capabilities(&CAPABILITIES);
    ide.host.on_process("devtunnel", move |_, _| {
        Ok(ProcessOutput { status: Some(0), stdout: user_show.into(), stderr: String::new() })
    });
    ide
}

fn stored(ide: &Ide, prefix: &str) -> Vec<String> {
    ide.host.storage().into_iter().filter(|(k, _)| k.starts_with(prefix)).map(|(_, v)| v).collect()
}

fn poll_timers(ide: &Ide) -> usize {
    ide.host.timers().keys().filter(|id| id.starts_with("poll:")).count()
}

#[test]
fn signed_in_starts_the_tunnel_and_remembers_the_choices() {
    let mut ide = ide(SIGNED_IN);
    assert_eq!(ide.forward_with(&["5173", "devtunnel", "tenant", "keep"]), Ok(None));
    assert_eq!(poll_timers(&ide), 1);
    assert!(ide.errors().is_empty());
    let runs = ide.host.process_runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].args, ["user", "show", "--json", "--nologo"]);
    assert_eq!(runs[0].cwd.as_deref(), Some(ROOT));
    assert_eq!(stored(&ide, "last-provider:"), ["devtunnel"]);
    assert_eq!(stored(&ide, "devtunnel-visibility:"), ["tenant"]);
    assert_eq!(stored(&ide, "devtunnel-keep:"), ["keep"]);
    assert_eq!(stored(&ide, "last-target:"), ["5173"]);
}

#[test]
fn non_local_targets_are_refused() {
    let mut ide = ide(SIGNED_IN);
    assert_eq!(ide.forward_with(&["example.com:80", "devtunnel"]), Err(Error::Invalid(LOCAL_ONLY.into())));
    assert!(ide.host.timers().is_empty());
    assert!(ide.host.process_runs().is_empty());
}

#[test]
fn dismissed_picks_cancel() {
    let mut ide = ide(SIGNED_IN);
    ide.host.answer_next_prompt(Some(&["5173"]));
    ide.host.answer_next_prompt(Some(&["devtunnel"]));
    ide.host.answer_next_prompt(None);
    assert_eq!(ide.run("forward-port", None), Err(Error::Cancelled));
    assert!(ide.host.timers().is_empty());
}

#[test]
fn signed_out_signs_in_first_and_keeps_the_start_waiting() {
    let mut ide = ide(SIGNED_OUT);
    assert_eq!(ide.forward_with(&["3000", "devtunnel", "private", "new", "github"]), Ok(None));
    assert_eq!(ide.host.timers().get(LOGIN_TIMER), Some(&1000));
    assert_eq!(poll_timers(&ide), 0);
    assert_eq!(stored(&ide, "last-target:"), ["3000"]);

    // The sign-in still runs: it keeps being polled, and a second one is refused.
    ide.advance(1000);
    ide.fire(LOGIN_TIMER);
    assert_eq!(ide.host.timers().get(LOGIN_TIMER), Some(&1000));
    assert_eq!(ide.run("sign-in", None), Err(Error::Invalid(SIGN_IN_BUSY.into())));
    assert_eq!(ide.forward_with(&["3000", "devtunnel", "private", "new"]), Err(Error::Invalid(SIGN_IN_BUSY.into())));
    assert_eq!(poll_timers(&ide), 0);
}

#[test]
fn sign_in_times_out_after_five_minutes() {
    let mut ide = ide(SIGNED_OUT);
    ide.host.answer_next_prompt(Some(&["microsoft"]));
    assert_eq!(ide.run("sign-in", Some("t1")), Ok(None));
    ide.advance(5 * 60_000);
    ide.fire(LOGIN_TIMER);
    assert!(!ide.host.timers().contains_key(LOGIN_TIMER));
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].notification.title, "Couldn't sign in to Dev Tunnels");
    assert_eq!(errors[0].notification.body, SIGN_IN_TIMEOUT);

    // Done: signing in again is allowed.
    ide.host.answer_next_prompt(Some(&["github"]));
    assert_eq!(ide.run("sign-in", None), Ok(None));
}

#[test]
fn refused_devtunnel_offers_to_open_permissions() {
    let mut ide = Ide::new();
    assert_eq!(ide.forward_with(&["5173", "devtunnel", "public", "new"]), Ok(None));
    assert!(ide.host.timers().is_empty());
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].notification.body.starts_with("devtunnel is not allowed"), "{}", errors[0].notification.body);
    assert_eq!(errors[0].actions, [NotificationAction::new("Open Permissions", "open-permissions")]);
    assert!(stored(&ide, "last-target:").is_empty());
}

/// Stores a tunnel record (the mock host must be installed).
fn record(id: &str, value: &str) -> String {
    let key = format!("devtunnel:0000000000000000:{id}");
    storage::set(&key, value).unwrap();
    key
}

#[test]
fn activation_deletes_the_tunnels_not_kept() {
    let mut ide = ide(SIGNED_IN);
    let kept = record("kept.euw", "private\t1\t1\thttp://localhost:3000");
    ide.restart();
    assert!(!ide.host.timers().contains_key(DELETE_TIMER), "kept tunnels stay");

    let left = record("left.euw", "public\t0\t1\thttp://localhost:5173");
    ide.restart();
    assert_eq!(ide.host.timers().get(DELETE_TIMER), Some(&1000));

    // The deletion never ends here: after a minute it is given up and its record kept.
    ide.fire(DELETE_TIMER);
    assert_eq!(ide.host.timers().get(DELETE_TIMER), Some(&1000));
    ide.advance(60_000);
    ide.fire(DELETE_TIMER);
    assert!(!ide.host.timers().contains_key(DELETE_TIMER));
    let storage = ide.host.storage();
    assert!(storage.contains_key(&kept) && storage.contains_key(&left));
}

#[test]
fn activation_deletes_kept_tunnels_that_never_went_live() {
    let mut ide = ide(SIGNED_IN);
    record("setup.euw", "unknown\t1\t0\thttp://localhost:3000");
    ide.restart();
    assert_eq!(ide.host.timers().get(DELETE_TIMER), Some(&1000));
}

/// Stores a tunnel record of `ROOT` (the mock host must be installed).
fn project_record(id: &str, value: &str) -> String {
    // FNV-1a 64, as the plugin hashes roots.
    let hash = ROOT.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let key = format!("devtunnel:{hash:016x}:{id}");
    storage::set(&key, value).unwrap();
    key
}

#[test]
fn reusing_a_kept_tunnel_with_other_access_forgets_its_visibility_until_live() {
    let mut ide = ide(SIGNED_IN);
    let key = project_record("x.euw", "private\t1\t1\thttp://localhost:3000");
    assert_eq!(ide.forward_with(&["3000", "devtunnel", "private", "keep"]), Ok(None));
    assert_eq!(ide.host.storage()[&key], "private\t1\t1\thttp://localhost:3000", "same access");
    ide.run("stop-all", None).unwrap();

    assert_eq!(ide.forward_with(&["3000", "devtunnel", "public", "keep"]), Ok(None));
    assert_eq!(ide.host.storage()[&key], "unknown\t1\t1\thttp://localhost:3000");
    // Stopped while its access changes: still kept (it went live before), not deleted.
    ide.run("stop-all", None).unwrap();
    assert!(!ide.host.timers().contains_key(DELETE_TIMER));
    assert!(ide.host.storage().contains_key(&key));
}

#[test]
fn activation_without_devtunnel_keeps_the_records() {
    let mut ide = Ide::new();
    let left = record("left.euw", "public\t0\t1\thttp://localhost:5173");
    ide.restart();
    assert!(ide.host.timers().is_empty());
    assert!(ide.host.storage().contains_key(&left));
}

#[test]
fn a_kept_tunnel_outlives_stop_all() {
    let mut ide = ide(SIGNED_IN);
    assert_eq!(ide.forward_with(&["3000", "devtunnel", "private", "keep"]), Ok(None));
    assert_eq!(ide.run("stop-all", None), Ok(Some("Stopped 1 tunnel.".into())));
    assert!(ide.host.timers().is_empty(), "nothing to delete");
}

#[test]
fn a_refused_login_is_reported_and_does_not_count_as_a_start() {
    let mut ide = Ide::with_capabilities(&[&CAPABILITIES[..], &["process:cloudflared"]].concat());
    ide.host.on_process("devtunnel", |_, _| {
        Ok(ProcessOutput { status: Some(0), stdout: SIGNED_OUT.into(), stderr: String::new() })
    });
    for port in 3000..3008 {
        ide.forward(&port.to_string()).unwrap();
    }
    // The host runs at most 8 children: the login can't start.
    assert_eq!(ide.forward_with(&["4000", "devtunnel", "private", "new", "microsoft"]), Ok(None));
    assert!(!ide.host.timers().contains_key(LOGIN_TIMER));
    let errors = ide.errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].notification.title, "Couldn't sign in to Dev Tunnels");
    assert_eq!(stored(&ide, "last-target:"), ["3007"]);
    // Nothing is signing in, so signing in is not refused as busy.
    ide.host.answer_next_prompt(Some(&["github"]));
    assert_eq!(ide.run("sign-in", None), Ok(None));
}

const ADD_3000: &str = r#"{"op":"add","target":"3000","provider":"devtunnel"}"#;

fn add_errors(ide: &Ide) -> Vec<Value> {
    ide.posted_op("add-result").into_iter().map(|m| m["error"].clone()).collect()
}

#[test]
fn the_window_adds_with_the_last_choices() {
    let mut ide = ide(SIGNED_IN);
    // No choices yet: private, new URL each time.
    assert_eq!(ide.send(ADD_3000), Ok(()));
    assert_eq!(add_errors(&ide), [Value::Null]);
    let rows = ide.last_state()["tunnels"].clone();
    assert_eq!((rows[0]["provider"].as_str(), rows[0]["visibility"].as_str()), (Some("devtunnel"), Some("Private")));

    ide.forward_with(&["5173", "devtunnel", "tenant", "keep"]).unwrap();
    assert_eq!(ide.send(r#"{"op":"add","target":"8080","provider":"devtunnel"}"#), Ok(()));
    assert_eq!(ide.last_state()["tunnels"][2]["visibility"], "Tenant");
    assert_eq!(ide.last_state()["tunnels"][2]["visibilityId"], "tenant");
    assert_eq!(stored(&ide, "last-provider:"), ["devtunnel"]);
    assert_eq!(stored(&ide, "last-target:"), ["8080"]);
}

#[test]
fn the_window_refuses_non_local_targets() {
    let mut ide = ide(SIGNED_IN);
    assert_eq!(ide.send(r#"{"op":"add","target":"example.com:80","provider":"devtunnel"}"#), Ok(()));
    assert_eq!(add_errors(&ide), [Value::from(LOCAL_ONLY)]);
    assert!(ide.host.process_runs().is_empty());
}

#[test]
fn the_window_signs_in_only_when_it_can_ask() {
    let mut ide = ide(SIGNED_OUT);
    // The sign-in pick is not answered (as where a page message can't ask).
    assert_eq!(ide.send(ADD_3000), Ok(()));
    assert_eq!(add_errors(&ide), [Value::from(SIGN_IN_FIRST)]);
    assert!(ide.host.timers().is_empty());

    ide.host.answer_next_prompt(Some(&["microsoft"]));
    assert_eq!(ide.send(ADD_3000), Ok(()));
    assert_eq!(add_errors(&ide)[1], Value::Null);
    assert_eq!(ide.host.timers().get(LOGIN_TIMER), Some(&1000));
    assert_eq!(ide.send(ADD_3000), Ok(()));
    assert_eq!(add_errors(&ide)[2], Value::from(SIGN_IN_BUSY));
}

#[test]
fn the_window_shows_a_refused_devtunnel_with_its_fix() {
    let mut ide = Ide::new();
    assert_eq!(ide.send(ADD_3000), Ok(()));
    let error = add_errors(&ide)[0].as_str().unwrap().to_owned();
    assert!(error.starts_with("devtunnel is not allowed"), "{error}");
    let providers = ide.last_state()["providers"].clone();
    assert_eq!(providers[1]["id"], "devtunnel");
    assert_eq!(providers[1]["available"], false);
    assert_eq!(providers[1]["fixes"], serde_json::json!(["permissions"]));
}

#[test]
fn removing_a_tunnel_from_the_window_forgets_it() {
    let mut ide = ide(SIGNED_IN);
    ide.forward_with(&["3000", "devtunnel", "private", "keep"]).unwrap();
    assert_eq!(ide.send(r#"{"op":"remove","id":"t1"}"#), Ok(()));
    assert!(ide.last_state()["tunnels"].as_array().unwrap().is_empty());
    assert!(!ide.host.timers().contains_key(DELETE_TIMER));
}

/// Sends `update` for tunnel t1 and returns its `update-result`.
fn update(ide: &mut Ide, fields: &str) -> Value {
    ide.send(&format!(r#"{{"op":"update","id":"t1",{fields}}}"#)).unwrap();
    ide.posted_op("update-result").pop().expect("an update-result")
}

fn row(ide: &Ide) -> Value {
    ide.last_state()["tunnels"][0].clone()
}

/// A running Dev Tunnel hosting the project's kept tunnel `x.euw` for port 3000, privately.
fn kept_and_running(ide: &mut Ide) -> String {
    let key = project_record("x.euw", "private\t1\t1\thttp://localhost:3000");
    assert_eq!(ide.forward_with(&["3000", "devtunnel", "private", "keep"]), Ok(None));
    key
}

#[test]
fn the_window_offers_every_dev_tunnels_visibility_and_keeping_the_url() {
    let mut ide = ide(SIGNED_IN);
    ide.send(r#"{"op":"snapshot"}"#).unwrap();
    let providers = ide.last_state()["providers"].clone();
    assert_eq!((&providers[0]["visibilities"], &providers[0]["keepsUrl"]), (&json!(["Public"]), &json!(false)));
    assert_eq!(
        (&providers[1]["visibilities"], &providers[1]["keepsUrl"]),
        (&json!(["Private", "Tenant", "Public"]), &json!(true))
    );
}

#[test]
fn changing_the_visibility_of_a_running_dev_tunnel_restarts_it_with_the_new_access() {
    let mut ide = ide(SIGNED_IN);
    let key = kept_and_running(&mut ide);
    let timer = ide.host.timers().into_keys().find(|id| id.starts_with("poll:")).unwrap();
    ide.fire(&timer);
    assert_eq!((row(&ide)["visibility"].as_str(), row(&ide)["keepUrl"].as_bool()), (Some("Private"), Some(true)));
    let result = update(&mut ide, r#""visibility":"Public""#);
    assert_eq!((&result["error"], &result["notice"]), (&Value::Null, &json!(SETTINGS_CHANGED)));
    let tunnel = row(&ide);
    assert_eq!(
        (&tunnel["id"], &tunnel["visibility"], &tunnel["status"]),
        (&json!("t1"), &json!("Public"), &json!("starting"))
    );
    // The kept tunnel is hosted again with its access being changed, not deleted.
    assert_eq!(ide.host.storage()[&key], "unknown\t1\t1\thttp://localhost:3000");
    assert!(!ide.host.timers().contains_key(DELETE_TIMER));
    assert_eq!(poll_timers(&ide), 1, "polled again under the same timer");
    ide.fire(&timer);
    assert_eq!(row(&ide)["output"], json!(["started: devtunnel", "started: devtunnel"]));
}

#[test]
fn a_visibility_dev_tunnels_does_not_offer_is_refused() {
    let mut ide = ide(SIGNED_IN);
    kept_and_running(&mut ide);
    let result = update(&mut ide, r#""visibility":"Tailnet""#);
    assert_eq!(result["error"], "Dev Tunnels does not offer that visibility.");
    assert_eq!(row(&ide)["visibility"], "Private");
}

#[test]
fn a_dev_tunnel_target_must_stay_on_this_computer() {
    let mut ide = ide(SIGNED_IN);
    kept_and_running(&mut ide);
    let result = update(&mut ide, r#""target":"example.com:80""#);
    assert_eq!(result["error"], LOCAL_ONLY);
    assert_eq!(row(&ide)["target"], "localhost:3000");
}

#[test]
fn turning_keep_url_off_needs_no_restart_and_deletes_the_tunnel_when_it_stops() {
    let mut ide = ide(SIGNED_IN);
    let key = kept_and_running(&mut ide);
    let result = update(&mut ide, r#""keepUrl":false"#);
    assert_eq!((&result["error"], &result["notice"]), (&Value::Null, &Value::Null));
    assert_eq!(row(&ide)["keepUrl"], false);
    assert_eq!(ide.host.storage()[&key], "private\t0\t1\thttp://localhost:3000");
    assert!(!ide.host.timers().contains_key(DELETE_TIMER), "still hosted");
    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    assert_eq!(ide.host.timers().get(DELETE_TIMER), Some(&1000));
}

#[test]
fn keep_url_of_a_stopped_dev_tunnel_is_stored_and_turning_it_off_deletes_the_tunnel() {
    let mut ide = ide(SIGNED_IN);
    let key = kept_and_running(&mut ide);
    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    assert!(!ide.host.timers().contains_key(DELETE_TIMER), "kept");
    update(&mut ide, r#""keepUrl":true"#);
    assert_eq!(ide.host.storage()[&key], "private\t1\t1\thttp://localhost:3000");
    assert!(!ide.host.timers().contains_key(DELETE_TIMER));
    update(&mut ide, r#""keepUrl":false"#);
    assert_eq!(ide.host.storage()[&key], "private\t0\t1\thttp://localhost:3000");
    assert_eq!(ide.host.timers().get(DELETE_TIMER), Some(&1000));
}

/// An IDE that may run both CLIs, signed in to Dev Tunnels.
fn both_clis() -> Ide {
    let ide = Ide::with_capabilities(&[&CAPABILITIES[..], &["process:cloudflared"]].concat());
    ide.host.on_process("devtunnel", |_, _| {
        Ok(ProcessOutput { status: Some(0), stdout: SIGNED_IN.into(), stderr: String::new() })
    });
    ide
}

#[test]
fn switching_a_running_kept_dev_tunnel_to_cloudflare_keeps_its_tunnel() {
    let mut ide = both_clis();
    let key = kept_and_running(&mut ide);
    let result = update(&mut ide, r#""provider":"cloudflare""#);
    assert_eq!(result["notice"], SETTINGS_CHANGED);
    let tunnel = row(&ide);
    assert_eq!(
        (&tunnel["provider"], &tunnel["visibility"], &tunnel["keepUrl"], &tunnel["status"]),
        (&json!("cloudflare"), &json!("Public"), &json!(false), &json!("starting"))
    );
    assert_eq!(ide.host.storage()[&key], "private\t1\t1\thttp://localhost:3000", "kept, as on remove");
    assert!(!ide.host.timers().contains_key(DELETE_TIMER));
}

#[test]
fn switching_a_running_dev_tunnel_not_kept_to_cloudflare_deletes_its_tunnel() {
    let mut ide = both_clis();
    kept_and_running(&mut ide);
    update(&mut ide, r#""keepUrl":false"#);
    let result = update(&mut ide, r#""provider":"cloudflare""#);
    assert_eq!(result["notice"], SETTINGS_CHANGED);
    assert_eq!(row(&ide)["provider"], "cloudflare");
    assert_eq!(ide.host.timers().get(DELETE_TIMER), Some(&1000));
}

#[test]
fn switching_a_stopped_cloudflare_tunnel_to_dev_tunnels_takes_its_options() {
    let mut ide = both_clis();
    ide.forward("3000").unwrap();
    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    let result = update(&mut ide, r#""provider":"devtunnel""#);
    assert_eq!((&result["error"], &result["notice"]), (&Value::Null, &Value::Null));
    update(&mut ide, r#""visibility":"Tenant""#);
    update(&mut ide, r#""keepUrl":true"#);
    let tunnel = row(&ide);
    assert_eq!(
        (&tunnel["provider"], &tunnel["visibility"], &tunnel["keepUrl"], &tunnel["status"]),
        (&json!("devtunnel"), &json!("Tenant"), &json!(true), &json!("stopped"))
    );
}

#[test]
fn switching_a_stopped_kept_dev_tunnel_away_and_back_keeps_its_tunnel() {
    let mut ide = both_clis();
    let key = kept_and_running(&mut ide);
    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    update(&mut ide, r#""provider":"cloudflare""#);
    update(&mut ide, r#""provider":"devtunnel""#);
    assert_eq!(row(&ide)["keepUrl"], false, "Cloudflare dropped keep-URL");
    assert_eq!(ide.host.storage()[&key], "private\t1\t1\thttp://localhost:3000", "still kept");
    assert!(!ide.host.timers().contains_key(DELETE_TIMER), "not deleted");
}
