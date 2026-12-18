//! The JSON messages between the Tunnels window's page and the plugin (pure).

use crate::edit::Edit;
use crate::failure::{Failure, Fix};
use crate::ports::ListeningPort;
use crate::provider::Provider;
use crate::tunnel::{Status, Tunnel};
use serde::{Deserialize, Serialize};

/// Which fix link of an unavailable provider the page asks for.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum FixKind {
    Permissions,
    Install,
}

/// A message from the page. Unknown ops and malformed JSON are not requests.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub(crate) enum Request {
    Snapshot,
    Detect,
    Add {
        target: String,
        provider: String,
    },
    Start {
        id: String,
    },
    Stop {
        id: String,
    },
    StopAll,
    Remove {
        id: String,
    },
    Copy {
        id: String,
    },
    Open {
        id: String,
    },
    Fix {
        provider: String,
        fix: FixKind,
    },
    /// Edits a tunnel: a field left out stays as it is.
    Update {
        id: String,
        #[serde(flatten)]
        edit: Edit,
    },
}

pub(crate) fn parse(text: &str) -> Option<Request> {
    serde_json::from_str(text).ok()
}

/// A provider as the page lists it.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct ProviderState {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    /// One short sentence on what it costs or needs.
    pub summary: &'static str,
    pub available: bool,
    pub reason: Option<String>,
    pub fixes: Vec<&'static str>,
    /// The labels of the visibilities it offers; the first is the default.
    pub visibilities: Vec<&'static str>,
    #[serde(rename = "keepsUrl")]
    pub keeps_url: bool,
}

impl ProviderState {
    /// `failure` is why the provider can't run now, if it can't.
    pub(crate) fn new(provider: &dyn Provider, failure: Option<&Failure>) -> Self {
        Self {
            id: provider.id().as_str(),
            name: provider.name(),
            note: provider.note(),
            summary: provider.summary(),
            available: failure.is_none(),
            reason: failure.map(|f| f.message.clone()),
            fixes: failure.map(|f| f.fixes.iter().map(|fix| fix_name(*fix)).collect()).unwrap_or_default(),
            visibilities: provider.visibilities().iter().map(|v| v.label()).collect(),
            keeps_url: provider.keeps_url(),
        }
    }
}

fn fix_name(fix: Fix) -> &'static str {
    match fix {
        Fix::OpenPermissions => "permissions",
        Fix::Install => "install",
        // Tunnels' fixes, not a provider's: the page has no button for them.
        Fix::SignIn => "sign-in",
        Fix::EnableFeature => "enable",
    }
}

#[derive(Serialize)]
struct TunnelView<'a> {
    id: &'a str,
    name: &'a str,
    target: String,
    provider: &'static str,
    #[serde(rename = "providerName")]
    provider_name: &'static str,
    visibility: &'static str,
    /// The stable id of `visibility`, for the page to pick an icon by.
    #[serde(rename = "visibilityId")]
    visibility_id: &'static str,
    #[serde(rename = "keepUrl")]
    keep_url: bool,
    #[serde(rename = "autoStart")]
    auto_start: bool,
    status: &'static str,
    url: Option<&'a str>,
    reason: Option<String>,
    output: &'a [String],
}

impl<'a> TunnelView<'a> {
    fn new(t: &'a Tunnel) -> Self {
        Self {
            id: &t.id,
            name: &t.name,
            target: t.target.label(),
            provider: t.provider.as_str(),
            provider_name: crate::provider::provider(t.provider).name(),
            visibility: t.visibility.label(),
            visibility_id: t.visibility.as_str(),
            keep_url: t.keep_url,
            auto_start: t.auto_start,
            status: status_name(t.status),
            url: t.url.as_deref(),
            reason: t.reason(),
            output: &t.output,
        }
    }
}

fn status_name(status: Status) -> &'static str {
    match status {
        Status::Starting => "starting",
        Status::Live => "live",
        Status::Failed => "failed",
        Status::Stopped => "stopped",
    }
}

#[derive(Serialize)]
struct State<'a> {
    op: &'static str,
    project: &'a str,
    /// Posted from a call with a window, so only that window's page gets it: the page
    /// takes its project from it. Other states only update a page already on `project`.
    window: bool,
    tunnels: Vec<TunnelView<'a>>,
    providers: &'a [ProviderState],
    #[serde(rename = "lastProvider")]
    last_provider: &'a str,
    /// Listening ports to suggest in the project: not forwarded yet.
    detected: &'a [ListeningPort],
}

/// The whole window state for one project; `window` as in [`State`].
pub(crate) fn state_json(
    project: &str,
    window: bool,
    tunnels: &[&Tunnel],
    providers: &[ProviderState],
    last_provider: &str,
    detected: &[ListeningPort],
) -> String {
    let state = State {
        op: "state",
        project,
        window,
        tunnels: tunnels.iter().map(|t| TunnelView::new(t)).collect(),
        providers,
        last_provider,
        detected,
    };
    to_json(&state)
}

#[derive(Serialize)]
struct AddResult<'a> {
    op: &'static str,
    project: &'a str,
    error: Option<&'a str>,
}

/// The reply to `add`: `error` is why nothing started.
pub(crate) fn add_result_json(project: &str, error: Option<&str>) -> String {
    to_json(&AddResult { op: "add-result", project, error })
}

#[derive(Serialize)]
struct UpdateResult<'a> {
    op: &'static str,
    project: &'a str,
    id: &'a str,
    error: Option<&'a str>,
    notice: Option<&'a str>,
}

/// The reply to `update`: `error` is why nothing changed, `notice` a message to show.
pub(crate) fn update_result_json(project: &str, id: &str, error: Option<&str>, notice: Option<&str>) -> String {
    to_json(&UpdateResult { op: "update-result", project, id, error, notice })
}

fn to_json(value: &impl Serialize) -> String {
    // Plain structs of strings and bools always serialize.
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::rank;
    use crate::provider::{ProviderId, provider};
    use crate::target::parse as parse_target;
    use crate::tunnel::Visibility;
    use serde_json::{Value, json};

    fn tunnel(status: Status) -> Tunnel {
        Tunnel {
            id: "t1".into(),
            name: "web".into(),
            project: "/p".into(),
            target: parse_target("5173").unwrap(),
            provider: ProviderId::Cloudflare,
            visibility: Visibility::Public,
            status,
            url: None,
            error: None,
            fixes: Vec::new(),
            output: vec![],
            run_lines: 0,
            output_seq: 0,
            auto_start: false,
            from_window: true,
            keep_url: false,
            devtunnel_id: None,
            https_port: None,
        }
    }

    fn id(s: &str) -> String {
        s.to_string()
    }

    #[test]
    fn every_op_parses() {
        let cases = [
            (r#"{"op":"snapshot"}"#, Request::Snapshot),
            (r#"{"op":"detect"}"#, Request::Detect),
            (
                r#"{"op":"add","target":"5173","provider":"cloudflare"}"#,
                Request::Add { target: id("5173"), provider: id("cloudflare") },
            ),
            (r#"{"op":"start","id":"t1"}"#, Request::Start { id: id("t1") }),
            (r#"{"op":"stop","id":"t1"}"#, Request::Stop { id: id("t1") }),
            (r#"{"op":"stop-all"}"#, Request::StopAll),
            (r#"{"op":"remove","id":"t1"}"#, Request::Remove { id: id("t1") }),
            (r#"{"op":"copy","id":"t1"}"#, Request::Copy { id: id("t1") }),
            (r#"{"op":"open","id":"t1"}"#, Request::Open { id: id("t1") }),
            (
                r#"{"op":"fix","provider":"cloudflare","fix":"permissions"}"#,
                Request::Fix { provider: id("cloudflare"), fix: FixKind::Permissions },
            ),
            (
                r#"{"op":"fix","provider":"cloudflare","fix":"install"}"#,
                Request::Fix { provider: id("cloudflare"), fix: FixKind::Install },
            ),
            (r#"{"op":"update","id":"t1"}"#, Request::Update { id: id("t1"), edit: Edit::default() }),
            (
                r#"{"op":"update","id":"t1","name":"web","target":"4000","provider":"cloudflare","visibility":"Public","keepUrl":true,"autoStart":false}"#,
                Request::Update {
                    id: id("t1"),
                    edit: Edit {
                        name: Some(id("web")),
                        target: Some(id("4000")),
                        provider: Some(id("cloudflare")),
                        visibility: Some(id("Public")),
                        keep_url: Some(true),
                        auto_start: Some(false),
                    },
                },
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(parse(text), Some(expected), "{text}");
        }
    }

    #[test]
    fn extra_fields_are_tolerated() {
        assert_eq!(parse(r#"{"op":"stop","id":"t1","later":true}"#), Some(Request::Stop { id: id("t1") }));
    }

    #[test]
    fn unknown_ops_and_bad_json_are_ignored() {
        for text in [
            r#"{"op":"detected"}"#,
            r#"{"op":"fix","provider":"cloudflare","fix":"reboot"}"#,
            r#"{"id":"t1"}"#,
            r#"{"op":7}"#,
            r#"[]"#,
            "null",
            "not json",
            "",
            r#"{"op":"snapshot""#,
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn missing_or_mistyped_fields_are_ignored() {
        for text in [
            r#"{"op":"add","target":"5173"}"#,
            r#"{"op":"add","provider":"cloudflare"}"#,
            r#"{"op":"start"}"#,
            r#"{"op":"stop","id":3}"#,
            r#"{"op":"fix","provider":"cloudflare"}"#,
            r#"{"op":"fix","fix":"install"}"#,
            r#"{"op":"update"}"#,
            r#"{"op":"update","id":3}"#,
            r#"{"op":"update","id":"t1","target":5173}"#,
            r#"{"op":"update","id":"t1","keepUrl":"yes"}"#,
            r#"{"op":"update","id":"t1","autoStart":1}"#,
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    fn cloudflare_state(failure: Option<&Failure>) -> ProviderState {
        ProviderState::new(provider(ProviderId::Cloudflare), failure)
    }

    #[test]
    fn available_provider_state() {
        let state = cloudflare_state(None);
        assert_eq!(
            serde_json::to_value(&state).unwrap(),
            json!({
                "id": "cloudflare",
                "name": "Cloudflare",
                "note": "Anyone with this link can open it.",
                "summary": "Free, no account. A new random URL each start.",
                "available": true,
                "reason": null,
                "fixes": [],
                "visibilities": ["Public"],
                "keepsUrl": false,
            })
        );
    }

    #[test]
    fn unavailable_provider_state_carries_reason_and_fixes() {
        let failure = Failure { message: "not found".into(), fixes: vec![Fix::Install, Fix::OpenPermissions] };
        let state = cloudflare_state(Some(&failure));
        assert!(!state.available);
        assert_eq!(state.reason.as_deref(), Some("not found"));
        assert_eq!(state.fixes, ["install", "permissions"]);
    }

    fn parsed(json: &str) -> Value {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn state_lists_tunnels_providers_and_last_provider() {
        let mut live = tunnel(Status::Live);
        live.url = Some("https://a.trycloudflare.com".into());
        let mut failed = tunnel(Status::Failed);
        failed.id = "t2".into();
        failed.error = Some("cloudflared exited with code 1".into());
        let mut stopped = tunnel(Status::Stopped);
        stopped.id = "t3".into();
        let mut starting = tunnel(Status::Starting);
        starting.id = "t4".into();
        let tunnels = [&live, &failed, &stopped, &starting];
        let providers = [cloudflare_state(None)];
        let node = ListeningPort { folder: Some("/p/web".into()), ..ListeningPort::new(5173, "node", 42) };
        let detected = rank(vec![node, ListeningPort::new(5000, "claude", 7)], "/p");
        let value = parsed(&state_json("/p", true, &tunnels, &providers, "cloudflare", &detected));

        let tunnel_json = |id: &str, status: &str, url: Value, reason: Value| {
            json!({
                "id": id, "name": "web", "target": "localhost:5173", "provider": "cloudflare",
                "providerName": "Cloudflare", "visibility": "Public", "visibilityId": "public", "status": status,
                "keepUrl": false, "autoStart": false, "url": url, "reason": reason, "output": [],
            })
        };
        assert_eq!(
            value,
            json!({
                "op": "state",
                "project": "/p",
                "window": true,
                "tunnels": [
                    tunnel_json("t1", "live", json!("https://a.trycloudflare.com"), Value::Null),
                    tunnel_json("t2", "failed", Value::Null, json!("cloudflared exited with code 1")),
                    tunnel_json("t3", "stopped", Value::Null, json!("Not forwarded")),
                    tunnel_json("t4", "starting", Value::Null, json!("Waiting for cloudflared...")),
                ],
                "providers": [{
                    "id": "cloudflare", "name": "Cloudflare", "note": "Anyone with this link can open it.",
                    "summary": "Free, no account. A new random URL each start.",
                    "available": true, "reason": null, "fixes": [],
                    "visibilities": ["Public"], "keepsUrl": false,
                }],
                "lastProvider": "cloudflare",
                "detected": [
                    {"port": 5173, "process": "node", "folder": "/p/web", "label": "web/", "inProject": true, "hidden": false, "uptime": null},
                    {"port": 5000, "process": "claude", "folder": null, "label": "", "inProject": false, "hidden": true, "uptime": null},
                ],
            })
        );
    }

    #[test]
    fn empty_state() {
        let value = parsed(&state_json("/p", false, &[], &[], "cloudflare", &[]));
        assert_eq!(value["window"], json!(false));
        assert_eq!(value["tunnels"], json!([]));
        assert_eq!(value["providers"], json!([]));
        assert_eq!(value["detected"], json!([]));
    }

    #[test]
    fn project_text_is_escaped() {
        let root = "/p/\"quoted\"\\x";
        assert_eq!(parsed(&state_json(root, true, &[], &[], "cloudflare", &[]))["project"], json!(root));
    }

    #[test]
    fn tunnel_view_carries_settings_and_output() {
        let mut t = tunnel(Status::Live);
        t.keep_url = true;
        t.auto_start = true;
        t.push_output("\x1b[32mINF\x1b[0m up");
        t.push_output("second");
        let value = parsed(&state_json("/p", true, &[&t], &[], "cloudflare", &[]));
        let view = &value["tunnels"][0];
        assert_eq!(view["keepUrl"], json!(true));
        assert_eq!(view["autoStart"], json!(true));
        assert_eq!(view["output"], json!(["INF up", "second"]));
    }

    #[test]
    fn update_result_carries_error_and_notice() {
        assert_eq!(
            parsed(&update_result_json("/p", "t1", None, Some("Settings changed."))),
            json!({"op": "update-result", "project": "/p", "id": "t1", "error": null, "notice": "Settings changed."})
        );
        assert_eq!(
            parsed(&update_result_json("/p", "t1", Some("Enter a port"), None)),
            json!({"op": "update-result", "project": "/p", "id": "t1", "error": "Enter a port", "notice": null})
        );
    }

    #[test]
    fn add_result_started_and_refused() {
        assert_eq!(parsed(&add_result_json("/p", None)), json!({"op": "add-result", "project": "/p", "error": null}));
        assert_eq!(
            parsed(&add_result_json("/p", Some("Enter a port"))),
            json!({"op": "add-result", "project": "/p", "error": "Enter a port"})
        );
    }
}
