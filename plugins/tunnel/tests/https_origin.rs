//! Sharing a local https server: a local http port is probed right before each start of its
//! tunnel (new, Retry, auto-start, edit restart). Mock children don't show their command
//! line, so the scheme a tunnel got shows in its saved config and in the origin a kept
//! Tailscale tunnel stores its port under (the cloudflared command line itself is covered
//! by the plugin's unit tests).

mod common;

use common::{CAPABILITIES, Ide};
use openidea_plugin::{Error, HttpResponse};
use serde_json::Value;
use tunnel::messages::SETTINGS_CHANGED;

const MACOS: &str = include_str!("fixtures/lsof-macos.txt");
const PLAIN_HTTP: &str = "received corrupt message of type InvalidContentType";
const ADD_5173: &str = r#"{"op":"add","target":"5173","provider":"cloudflare"}"#;

/// An IDE that may run tailscale, whose local server answers `answer`.
fn ide(answer: fn() -> Result<HttpResponse, Error>) -> Ide {
    let capabilities: Vec<&str> = CAPABILITIES.iter().chain(&["process:tailscale"]).copied().collect();
    let ide = Ide::with_capabilities(&capabilities);
    ide.host.on_fetch(move |_| answer());
    ide
}

fn tls() -> Result<HttpResponse, Error> {
    Err(Error::Failed("invalid peer certificate: UnknownIssuer".into()))
}

fn plain() -> Result<HttpResponse, Error> {
    Err(Error::Failed(PLAIN_HTTP.into()))
}

/// No server listens yet.
fn down() -> Result<HttpResponse, Error> {
    Err(Error::Failed("tcp connect error: Connection refused (os error 61)".into()))
}

/// The probes sent, as `METHOD url`.
fn probes(ide: &Ide) -> Vec<String> {
    ide.host.requests().iter().map(|r| format!("{} {}", r.method, r.url)).collect()
}

/// The origins kept Tailscale tunnels store their port under, sorted.
fn kept_origins(ide: &Ide) -> Vec<String> {
    let keys = ide.host.storage().into_keys();
    let mut origins: Vec<String> =
        keys.filter_map(|k| Some(k.strip_prefix("tailscale-port:")?.split_once(':')?.1.to_string())).collect();
    origins.sort();
    origins
}

/// The targets of the project's saved tunnels, in order.
fn saved_targets(ide: &Ide) -> Vec<String> {
    let (_, json) = ide.host.storage().into_iter().find(|(k, _)| k.starts_with("tunnels:")).expect("saved tunnels");
    let saved: Value = serde_json::from_str(&json).unwrap();
    saved["tunnels"].as_array().unwrap().iter().map(|t| t["target"].as_str().unwrap().to_string()).collect()
}

/// Forwards `answer` (typed, or picked when ports are suggested) with a kept Tailscale tunnel.
fn forward_kept(ide: &mut Ide, answer: &str) {
    assert_eq!(ide.forward_with(&[answer, "tailscale", "tailnet", "keep"]), Ok(None));
    assert!(ide.errors().is_empty(), "{:?}", ide.errors());
}

fn update(ide: &mut Ide, fields: &str) -> Value {
    ide.send(&format!(r#"{{"op":"update","id":"t1",{fields}}}"#)).unwrap();
    ide.posted_op("update-result").pop().expect("an update-result")
}

#[test]
fn a_typed_port_of_an_https_server_is_shared_over_https() {
    let mut ide = ide(|| Ok(HttpResponse { status: 404, ..HttpResponse::default() }));
    forward_kept(&mut ide, "5173");
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/"]);
    assert_eq!(ide.host.requests()[0].timeout_ms, Some(1500));
    assert_eq!(kept_origins(&ide), ["https://localhost:5173"]);
    assert_eq!(saved_targets(&ide), ["https://localhost:5173"]);
    // What the user typed is remembered as typed.
    assert_eq!(ide.host.storage().into_iter().find(|(k, _)| k.starts_with("last-target:")).unwrap().1, "5173");
}

#[test]
fn a_picked_port_of_an_https_server_is_shared_over_https() {
    let mut ide = ide(tls);
    ide.lsof_prints(MACOS, 0);
    forward_kept(&mut ide, "5173");
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/"]);
    assert_eq!(kept_origins(&ide), ["https://localhost:5173"]);
}

#[test]
fn a_plain_http_server_stays_http() {
    let mut ide = ide(plain);
    forward_kept(&mut ide, "127.0.0.1:5173");
    assert_eq!(probes(&ide), ["HEAD https://127.0.0.1:5173/"]);
    assert_eq!(kept_origins(&ide), ["http://127.0.0.1:5173"]);
}

#[test]
fn a_typed_http_url_of_an_https_server_is_upgraded() {
    let mut ide = ide(tls);
    forward_kept(&mut ide, "http://localhost:5173");
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/"]);
    assert_eq!(kept_origins(&ide), ["https://localhost:5173"]);
}

#[test]
fn https_and_remote_targets_are_never_probed() {
    let mut ide = ide(tls);
    for target in ["https://localhost:3000", "example.com:8080", "http://example.com:8080"] {
        assert_eq!(ide.forward(target), Ok(None), "{target}");
    }
    assert!(probes(&ide).is_empty());
    assert_eq!(saved_targets(&ide), ["https://localhost:3000", "http://example.com:8080", "http://example.com:8080"]);
}

#[test]
fn the_forward_form_probes_the_same_way() {
    let mut ide = ide(tls);
    // Keep the Tailscale URL, which the form then uses too.
    forward_kept(&mut ide, "https://localhost:3000");
    ide.send(r#"{"op":"add","target":"5173","provider":"tailscale"}"#).unwrap();
    assert_eq!(ide.posted_op("add-result").pop().unwrap()["error"], Value::Null);
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/"]);
    assert_eq!(kept_origins(&ide), ["https://localhost:3000", "https://localhost:5173"]);
}

#[test]
fn retrying_a_tunnel_saved_while_its_server_was_down_starts_it_over_https() {
    let mut ide = ide(down);
    forward_kept(&mut ide, "5173");
    ide.run("stop", Some("t1")).unwrap();
    assert_eq!(saved_targets(&ide), ["http://localhost:5173"]);

    ide.restart();
    ide.host.on_fetch(|_| tls());
    ide.send(r#"{"op":"start","id":"t1"}"#).unwrap();
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/", "HEAD https://localhost:5173/"]);
    assert_eq!(saved_targets(&ide), ["https://localhost:5173"]);
    assert_eq!(kept_origins(&ide), ["http://localhost:5173", "https://localhost:5173"]);
    assert_eq!(ide.last_state()["tunnels"][0]["status"], "starting");
}

#[test]
fn an_auto_start_probes_and_starts_over_https() {
    let mut ide = ide(down);
    ide.send(ADD_5173).unwrap();
    update(&mut ide, r#""autoStart":true"#);
    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    assert_eq!(saved_targets(&ide), ["http://localhost:5173"]);

    ide.host.on_fetch(|_| tls());
    ide.restart();
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/", "HEAD https://localhost:5173/"]);
    assert_eq!(saved_targets(&ide), ["https://localhost:5173"]);
    assert!(ide.host.timers().keys().any(|id| id.starts_with("poll:")), "it runs");
}

#[test]
fn editing_a_stopped_tunnel_does_not_probe_until_it_starts() {
    let mut ide = ide(tls);
    ide.send(ADD_5173).unwrap();
    ide.send(r#"{"op":"stop","id":"t1"}"#).unwrap();
    let result = update(&mut ide, r#""target":"4000""#);
    assert_eq!((&result["error"], &result["notice"]), (&Value::Null, &Value::Null));
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/"]);
    assert_eq!(saved_targets(&ide), ["http://localhost:4000"]);

    ide.send(r#"{"op":"start","id":"t1"}"#).unwrap();
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/", "HEAD https://localhost:4000/"]);
    assert_eq!(saved_targets(&ide), ["https://localhost:4000"]);
}

#[test]
fn retyping_the_port_of_an_https_tunnel_keeps_it_https() {
    let mut ide = ide(tls);
    ide.send(ADD_5173).unwrap();
    assert_eq!(probes(&ide).len(), 1);

    // Same host and port: no probe, no restart (the scheme stays https).
    for same in ["5173", "localhost:5173"] {
        let result = update(&mut ide, &format!(r#""target":"{same}""#));
        assert_eq!((&result["error"], &result["notice"]), (&Value::Null, &Value::Null), "{same}");
    }
    assert_eq!(probes(&ide).len(), 1);

    // A typed http restarts it, and its start probes: http to a TLS port can't work.
    assert_eq!(update(&mut ide, r#""target":"http://localhost:5173""#)["notice"], SETTINGS_CHANGED);
    assert_eq!(probes(&ide).len(), 2);
    assert_eq!(saved_targets(&ide), ["https://localhost:5173"]);

    // Another port too.
    assert_eq!(update(&mut ide, r#""target":"4000""#)["notice"], SETTINGS_CHANGED);
    assert_eq!(probes(&ide).last().unwrap(), "HEAD https://localhost:4000/");
    assert_eq!(ide.last_state()["tunnels"][0]["target"], "localhost:4000");
    assert_eq!(saved_targets(&ide), ["https://localhost:4000"]);
}
