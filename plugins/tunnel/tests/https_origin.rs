//! Sharing a local https server: the port is probed once before the tunnel starts. Mock
//! children don't show their command line, so the scheme a tunnel got shows in the origin a
//! kept Tailscale tunnel stores its port under (the cloudflared command line itself is
//! covered by the plugin's unit tests).

mod common;

use common::{CAPABILITIES, Ide};
use openidea_plugin::{Error, HttpResponse};
use serde_json::Value;
use tunnel::messages::SETTINGS_CHANGED;

const MACOS: &str = include_str!("fixtures/lsof-macos.txt");
const NET: [&str; 3] = ["net:localhost", "net:127.0.0.1", "process:tailscale"];
const PLAIN_HTTP: &str = "received corrupt message of type InvalidContentType";

/// An IDE that may probe local ports, whose local server answers `answer`.
fn ide(answer: fn() -> Result<HttpResponse, Error>) -> Ide {
    let capabilities: Vec<&str> = CAPABILITIES.iter().chain(&NET).copied().collect();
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

/// The probes sent, as `METHOD url`.
fn probes(ide: &Ide) -> Vec<String> {
    ide.host.requests().iter().map(|r| format!("{} {}", r.method, r.url)).collect()
}

/// The origins kept Tailscale tunnels store their port under.
fn kept_origins(ide: &Ide) -> Vec<String> {
    let keys = ide.host.storage().into_keys();
    keys.filter_map(|k| Some(k.strip_prefix("tailscale-port:")?.split_once(':')?.1.to_string())).collect()
}

/// Forwards `answer` (typed, or picked when ports are suggested) with a kept Tailscale tunnel.
fn forward_kept(ide: &mut Ide, answer: &str) {
    assert_eq!(ide.forward_with(&[answer, "tailscale", "tailnet", "keep"]), Ok(None));
    assert!(ide.errors().is_empty(), "{:?}", ide.errors());
}

#[test]
fn a_typed_port_of_an_https_server_is_shared_over_https() {
    let mut ide = ide(|| Ok(HttpResponse { status: 404, ..HttpResponse::default() }));
    forward_kept(&mut ide, "5173");
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/"]);
    assert_eq!(ide.host.requests()[0].timeout_ms, Some(1500));
    assert_eq!(kept_origins(&ide), ["https://localhost:5173"]);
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
fn without_the_capability_nothing_is_probed() {
    let mut ide = Ide::with_capabilities(&["project.read", "storage", "clipboard", "events", "process:tailscale"]);
    ide.host.on_fetch(|_| tls());
    forward_kept(&mut ide, "5173");
    assert!(probes(&ide).is_empty());
    assert_eq!(kept_origins(&ide), ["http://localhost:5173"]);
}

#[test]
fn a_typed_scheme_is_never_probed() {
    let mut ide = ide(tls);
    forward_kept(&mut ide, "http://localhost:5173");
    forward_kept(&mut ide, "https://localhost:3000");
    assert!(probes(&ide).is_empty());
    let mut origins = kept_origins(&ide);
    origins.sort();
    assert_eq!(origins, ["http://localhost:5173", "https://localhost:3000"]);
}

#[test]
fn the_forward_form_probes_the_same_way() {
    let mut ide = ide(tls);
    // Keep the Tailscale URL, which the form then uses too.
    forward_kept(&mut ide, "http://localhost:3000");
    ide.send(r#"{"op":"add","target":"5173","provider":"tailscale"}"#).unwrap();
    assert_eq!(ide.posted_op("add-result").pop().unwrap()["error"], Value::Null);
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/"]);
    let mut origins = kept_origins(&ide);
    origins.sort();
    assert_eq!(origins, ["http://localhost:3000", "https://localhost:5173"]);
}

fn update(ide: &mut Ide, target: &str) -> Value {
    ide.send(&format!(r#"{{"op":"update","id":"t1","target":"{target}"}}"#)).unwrap();
    ide.posted_op("update-result").pop().expect("an update-result")
}

#[test]
fn retyping_the_port_of_an_https_tunnel_keeps_it_https() {
    let mut ide = ide(tls);
    ide.send(r#"{"op":"add","target":"5173","provider":"cloudflare"}"#).unwrap();
    assert_eq!(probes(&ide).len(), 1);

    // Same host and port: no probe, no restart (the scheme stays https).
    for same in ["5173", "localhost:5173"] {
        let result = update(&mut ide, same);
        assert_eq!((&result["error"], &result["notice"]), (&Value::Null, &Value::Null), "{same}");
    }
    assert_eq!(probes(&ide).len(), 1);

    // A typed scheme switches it, without a probe.
    assert_eq!(update(&mut ide, "http://localhost:5173")["notice"], SETTINGS_CHANGED);
    assert_eq!(probes(&ide).len(), 1);

    // Another port is probed.
    assert_eq!(update(&mut ide, "4000")["notice"], SETTINGS_CHANGED);
    assert_eq!(probes(&ide), ["HEAD https://localhost:5173/", "HEAD https://localhost:4000/"]);
    assert_eq!(ide.last_state()["tunnels"][0]["target"], "localhost:4000");
    // It became https: typing that scheme changes nothing, typing http does.
    let result = update(&mut ide, "https://localhost:4000");
    assert_eq!((&result["error"], &result["notice"]), (&Value::Null, &Value::Null));
    assert_eq!(update(&mut ide, "http://localhost:4000")["notice"], SETTINGS_CHANGED);
    assert_eq!(probes(&ide).len(), 2);
}
