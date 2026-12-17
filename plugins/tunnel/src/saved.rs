//! A project's tunnel configs in storage: `tunnels:<root hash>` ->
//! `{"version":1,"tunnels":[{...}]}`. Runtime state (status, URL, output) is not saved.

use crate::provider::{ProviderId, provider};
use crate::target::{self, Target};
use crate::timer::root_hash;
use crate::tunnel::{Tunnel, Visibility};
use openidea_plugin::host::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const PREFIX: &str = "tunnels:";
const VERSION: u64 = 1;

/// One tunnel config, as stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Saved {
    pub name: String,
    /// `Target::origin()`.
    pub target: String,
    /// `ProviderId::as_str()`.
    pub provider: String,
    /// `Visibility::as_str()`.
    pub visibility: String,
    pub keep_url: bool,
    pub auto_start: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devtunnel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale_https_port: Option<u16>,
}

/// A saved config the supervisor can hold: every field checked against what its provider allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Restored {
    pub name: String,
    pub target: Target,
    pub provider: ProviderId,
    pub visibility: Visibility,
    pub keep_url: bool,
    pub auto_start: bool,
    pub devtunnel_id: Option<String>,
    pub https_port: Option<u16>,
}

impl Saved {
    /// The config of a tunnel. Provider state is kept only where the provider reuses it.
    pub fn of(t: &Tunnel) -> Self {
        let tailscale = t.provider == ProviderId::Tailscale;
        Self {
            name: t.name.clone(),
            target: t.target.origin(),
            provider: t.provider.as_str().to_string(),
            visibility: t.visibility.as_str().to_string(),
            keep_url: t.keep_url,
            auto_start: t.auto_start,
            devtunnel_id: t.devtunnel_id.clone().filter(|_| t.provider == ProviderId::DevTunnels),
            tailscale_https_port: t.https_port.filter(|_| tailscale && t.keep_url),
        }
    }

    /// The config the supervisor can hold; `None` for an unusable target or provider.
    pub fn restore(&self) -> Option<Restored> {
        let target = target::parse(&self.target).ok()?;
        let id = ProviderId::parse(&self.provider)?;
        let p = provider(id);
        let allowed = p.visibilities();
        let visibility =
            Visibility::parse(&self.visibility).filter(|v| allowed.contains(v)).or(allowed.first().copied())?;
        let name = if self.name.trim().is_empty() { target.label() } else { self.name.clone() };
        let keep_url = self.keep_url && p.keeps_url();
        Some(Restored {
            name,
            target,
            provider: id,
            visibility,
            keep_url,
            auto_start: self.auto_start,
            devtunnel_id: self.devtunnel_id.clone().filter(|_| id == ProviderId::DevTunnels),
            https_port: self.tailscale_https_port.filter(|_| id == ProviderId::Tailscale && keep_url),
        })
    }
}

/// The stored value of `tunnels`.
pub(crate) fn encode(tunnels: &[Saved]) -> String {
    json!({ "version": VERSION, "tunnels": tunnels }).to_string()
}

/// The tunnels of a stored value. An unknown version or an unparseable value gives none;
/// a malformed entry is skipped.
pub(crate) fn decode(value: &str) -> Vec<Saved> {
    let Ok(Value::Object(mut envelope)) = serde_json::from_str::<Value>(value) else { return Vec::new() };
    if envelope.get("version").and_then(Value::as_u64) != Some(VERSION) {
        return Vec::new();
    }
    let Some(Value::Array(entries)) = envelope.remove("tunnels") else { return Vec::new() };
    entries.into_iter().filter_map(|e| serde_json::from_value(e).ok()).collect()
}

fn key(root: &str) -> String {
    format!("{PREFIX}{}", root_hash(root))
}

/// The usable saved tunnels of `root`.
pub(crate) fn load(root: &str) -> Vec<Restored> {
    let value = storage::get(&key(root)).ok().flatten();
    value.map(|v| decode(&v)).unwrap_or_default().iter().filter_map(Saved::restore).collect()
}

/// Saves the tunnels of `root`; no tunnels delete the key. Whether storage took it.
pub(crate) fn save(root: &str, tunnels: &[Saved]) -> bool {
    let saved =
        if tunnels.is_empty() { storage::delete(&key(root)) } else { storage::set(&key(root), &encode(tunnels)) };
    saved.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::Status;
    use openidea_plugin::mock::MockHost;

    fn saved(provider: &str, visibility: &str) -> Saved {
        Saved {
            name: "web".into(),
            target: "http://localhost:3000".into(),
            provider: provider.into(),
            visibility: visibility.into(),
            keep_url: false,
            auto_start: true,
            devtunnel_id: None,
            tailscale_https_port: None,
        }
    }

    fn tunnel(provider: ProviderId, visibility: Visibility, keep_url: bool) -> Tunnel {
        Tunnel {
            id: "t1".into(),
            name: "web".into(),
            project: "/p".into(),
            target: target::parse("3000").unwrap(),
            provider,
            status: Status::Live,
            url: Some("https://x".into()),
            error: None,
            fixes: Vec::new(),
            output: vec!["line".into()],
            run_lines: 1,
            output_seq: 1,
            auto_start: true,
            from_window: true,
            visibility,
            keep_url,
            devtunnel_id: Some("abcd.euw".into()),
            https_port: Some(8443),
        }
    }

    #[test]
    fn encode_decode_round_trip() {
        let mut dev = saved("devtunnel", "tenant");
        dev.keep_url = true;
        dev.devtunnel_id = Some("abcd.euw".into());
        let mut ts = saved("tailscale", "tailnet");
        ts.tailscale_https_port = Some(8443);
        let all = vec![saved("cloudflare", "public"), dev, ts];
        assert_eq!(decode(&encode(&all)), all);
    }

    #[test]
    fn encoded_value_is_a_versioned_envelope_without_empty_provider_state() {
        let value: Value = serde_json::from_str(&encode(&[saved("cloudflare", "public")])).unwrap();
        assert_eq!(value["version"], 1);
        let entry = &value["tunnels"][0];
        assert_eq!(entry["target"], "http://localhost:3000");
        assert!(entry.get("devtunnel_id").is_none() && entry.get("tailscale_https_port").is_none());
    }

    #[test]
    fn of_keeps_provider_state_only_where_it_applies() {
        let cf = Saved::of(&tunnel(ProviderId::Cloudflare, Visibility::Public, false));
        assert_eq!((cf.devtunnel_id, cf.tailscale_https_port), (None, None));
        let dev = Saved::of(&tunnel(ProviderId::DevTunnels, Visibility::Private, true));
        assert_eq!((dev.devtunnel_id.as_deref(), dev.tailscale_https_port), (Some("abcd.euw"), None));
        let kept = Saved::of(&tunnel(ProviderId::Tailscale, Visibility::Tailnet, true));
        assert_eq!((kept.devtunnel_id, kept.tailscale_https_port), (None, Some(8443)));
        let unkept = Saved::of(&tunnel(ProviderId::Tailscale, Visibility::Tailnet, false));
        assert_eq!(unkept.tailscale_https_port, None);
        assert_eq!(
            (kept.name.as_str(), kept.target.as_str(), kept.provider.as_str(), kept.visibility.as_str()),
            ("web", "http://localhost:3000", "tailscale", "tailnet")
        );
        assert!(kept.auto_start);
    }

    #[test]
    fn unknown_or_missing_version_gives_nothing() {
        let entry = serde_json::to_value(saved("cloudflare", "public")).unwrap();
        for v in [
            json!({"version": 2, "tunnels": [entry]}),
            json!({"tunnels": [entry]}),
            json!({"version": "1", "tunnels": [entry]}),
            json!({"version": 1}),
            json!([entry]),
        ] {
            assert!(decode(&v.to_string()).is_empty(), "{v}");
        }
    }

    #[test]
    fn garbage_gives_nothing() {
        for v in ["", "not json", "null", "42", "{"] {
            assert!(decode(v).is_empty(), "{v:?}");
        }
    }

    #[test]
    fn a_malformed_entry_is_skipped_and_the_others_kept() {
        let good = serde_json::to_value(saved("cloudflare", "public")).unwrap();
        let value = json!({"version": 1, "tunnels": [good, {"name": "x"}, 7, good]});
        assert_eq!(decode(&value.to_string()), vec![saved("cloudflare", "public"); 2]);
    }

    #[test]
    fn restore_falls_back_to_the_provider_default_visibility() {
        let r = saved("cloudflare", "private").restore().unwrap();
        assert_eq!(r.visibility, Visibility::Public);
        let r = saved("devtunnel", "bogus").restore().unwrap();
        assert_eq!(r.visibility, provider(ProviderId::DevTunnels).visibilities()[0]);
        let r = saved("devtunnel", "tenant").restore().unwrap();
        assert_eq!(r.visibility, Visibility::Tenant);
    }

    #[test]
    fn restore_drops_keep_url_where_the_provider_cannot_keep() {
        let mut s = saved("cloudflare", "public");
        s.keep_url = true;
        assert!(!s.restore().unwrap().keep_url);
        let mut s = saved("devtunnel", "private");
        s.keep_url = true;
        assert!(s.restore().unwrap().keep_url);
    }

    #[test]
    fn restore_names_an_unnamed_tunnel_after_its_target() {
        let mut s = saved("cloudflare", "public");
        s.name = "  ".into();
        assert_eq!(s.restore().unwrap().name, "localhost:3000");
    }

    #[test]
    fn restore_skips_a_bad_target_or_provider() {
        let mut s = saved("cloudflare", "public");
        s.target = "not a target".into();
        assert_eq!(s.restore(), None);
        assert_eq!(saved("ngrok", "public").restore(), None);
    }

    #[test]
    fn restore_keeps_only_the_state_of_its_provider() {
        let mut s = saved("cloudflare", "public");
        s.devtunnel_id = Some("a.b".into());
        s.tailscale_https_port = Some(443);
        let r = s.restore().unwrap();
        assert_eq!((r.devtunnel_id, r.https_port), (None, None));
    }

    #[test]
    fn restore_keeps_a_tailscale_port_only_with_keep_url() {
        let mut s = saved("tailscale", "tailnet");
        s.tailscale_https_port = Some(8443);
        assert_eq!(s.restore().unwrap().https_port, None);
        s.keep_url = true;
        assert_eq!(s.restore().unwrap().https_port, Some(8443));
    }

    #[test]
    fn save_and_load_round_trip_through_storage() {
        let _host = MockHost::install().with_capabilities(&["storage"]);
        save("/p", &[saved("cloudflare", "public"), saved("nope", "public")]);
        assert_eq!(load("/p"), vec![saved("cloudflare", "public").restore().unwrap()]);
        assert!(load("/other").is_empty());
    }

    #[test]
    fn saving_no_tunnels_deletes_the_key() {
        let _host = MockHost::install().with_capabilities(&["storage"]);
        save("/p", &[saved("cloudflare", "public")]);
        assert_eq!(storage::keys(PREFIX).unwrap(), [key("/p")]);
        save("/p", &[]);
        assert!(storage::keys(PREFIX).unwrap().is_empty());
        assert!(load("/p").is_empty());
    }

    #[test]
    fn save_says_whether_storage_took_it() {
        let host = MockHost::install().with_capabilities(&["storage"]);
        assert!(save("/p", &[saved("cloudflare", "public")]));
        let _host = host.with_capabilities(&[]);
        assert!(!save("/p", &[]));
    }
}
