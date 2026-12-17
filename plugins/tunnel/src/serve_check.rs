//! Checks that tailscaled removed the foreground serve config of a stopped Tailscale tunnel:
//! `tailscale serve status --json` runs a moment after it stops.

use crate::tailscale::PROGRAM;
use openidea_plugin::host::Command;
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::collections::{HashMap, HashSet};

pub const VERIFY_TIMER: &str = "tailscale:verify";
/// tailscaled drops a foreground config when the CLI's connection closes: wait for it.
pub const VERIFY_DELAY_MS: u32 = 2000;

/// The HTTPS port a stopped Tailscale tunnel served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub root: String,
    pub port: u16,
    pub funnel: bool,
}

/// Stopped tunnels whose serve config is still to be checked.
#[derive(Default)]
pub struct Pending(Vec<Ended>);

impl Pending {
    /// Records a stopped tunnel; a port already recorded for the project is recorded once.
    pub fn add(&mut self, ended: Ended) {
        self.0.retain(|e| (e.root.as_str(), e.port) != (ended.root.as_str(), ended.port));
        self.0.push(ended);
    }

    pub fn take(&mut self) -> Vec<Ended> {
        std::mem::take(&mut self.0)
    }
}

/// `ipn.ServeConfig`: only its TCP ports and the foreground sessions' configs.
#[derive(Deserialize)]
struct ServeConfig {
    #[serde(rename = "TCP", default)]
    tcp: HashMap<String, IgnoredAny>,
    #[serde(rename = "Foreground", default)]
    foreground: HashMap<String, ServeConfig>,
}

impl ServeConfig {
    fn ports(&self, into: &mut HashSet<u16>) {
        into.extend(self.tcp.keys().filter_map(|port| port.parse::<u16>().ok()));
        for session in self.foreground.values() {
            session.ports(into);
        }
    }
}

/// `tailscale serve status --json`.
pub fn status_command() -> Command {
    Command::new(PROGRAM).args(["serve", "status", "--json"])
}

/// The ports `tailscale serve status --json` lists, foreground sessions' included; `None` when
/// the output is not a serve config.
pub fn served_ports(json: &str) -> Option<HashSet<u16>> {
    let config: ServeConfig = serde_json::from_str(json).ok()?;
    let mut ports = HashSet::new();
    config.ports(&mut ports);
    Some(ports)
}

/// The recorded tunnels whose port is still served and that no active Tailscale tunnel uses.
pub fn leftovers(ended: Vec<Ended>, served: &HashSet<u16>, in_use: &[u16]) -> Vec<Ended> {
    ended.into_iter().filter(|e| served.contains(&e.port) && !in_use.contains(&e.port)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reconstructed from the tailscale/tailscale source (ipn/serve.go, cmd/tailscale/cli/serve_legacy.go),
    // not recorded: a background config on 8443 and a foreground Funnel session on 443.
    const STATUS: &str = include_str!("../tests/fixtures/tailscale-serve-status.json");

    fn ended(root: &str, port: u16) -> Ended {
        Ended { root: root.into(), port, funnel: false }
    }

    #[test]
    fn lists_background_and_foreground_ports() {
        assert_eq!(served_ports(STATUS), Some(HashSet::from([443, 8443])));
    }

    #[test]
    fn an_empty_config_serves_nothing() {
        assert_eq!(served_ports("{}\n"), Some(HashSet::new()));
    }

    #[test]
    fn other_output_is_not_a_config() {
        for output in ["", "No serve config\n", "null", r#"{"TCP":[]}"#] {
            assert_eq!(served_ports(output), None, "{output:?}");
        }
    }

    #[test]
    fn odd_port_keys_are_skipped() {
        assert_eq!(served_ports(r#"{"TCP":{"x":{},"70000":{},"10000":{}}}"#), Some(HashSet::from([10000])));
    }

    #[test]
    fn status_runs_serve_status_as_json() {
        let command = status_command();
        assert_eq!(
            (command.program.as_str(), command.args),
            ("tailscale", vec!["serve".into(), "status".into(), "--json".into()])
        );
    }

    #[test]
    fn a_port_is_recorded_once_per_project() {
        let mut pending = Pending::default();
        pending.add(ended("/a", 443));
        pending.add(Ended { funnel: true, ..ended("/a", 443) });
        pending.add(ended("/b", 443));
        assert_eq!(pending.take(), [Ended { funnel: true, ..ended("/a", 443) }, ended("/b", 443)]);
        assert!(pending.take().is_empty());
    }

    #[test]
    fn leftovers_are_served_ports_no_tunnel_uses() {
        let all = vec![ended("/a", 443), ended("/a", 8443), ended("/b", 10000)];
        let served = HashSet::from([443, 8443]);
        assert_eq!(leftovers(all, &served, &[8443]), [ended("/a", 443)]);
    }
}
