//! The Dev Tunnels tunnels the plugin created, in storage:
//! `devtunnel:<root hash>:<tunnel id>` ->
//! `<visibility|unknown>\t<keep 0|1>\t<ready 0|1>\t<target origin>`.
//!
//! The visibility is `unknown` while an access change may have stopped halfway (it is known
//! again once the tunnel is live). A tunnel is ready once it went live: only a kept, ready
//! tunnel is reused, and any other one is deleted.
//!
//! Also the HTTPS ports of kept Tailscale tunnels: `tailscale-port:<root hash>:<target origin>` -> port.

use crate::devtunnel::Existing;
use crate::timer::root_hash;
use crate::tunnel::{Tunnel, Visibility};
use openidea_plugin::host::storage;

const PREFIX: &str = "devtunnel:";
const UNKNOWN: &str = "unknown";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub visibility: Option<Visibility>,
    pub keep: bool,
    pub ready: bool,
    pub origin: String,
}

impl Record {
    /// Whether the tunnel outlives its runs.
    fn kept(&self) -> bool {
        self.keep && self.ready
    }
}

pub fn key(root: &str, id: &str) -> String {
    format!("{PREFIX}{}:{id}", root_hash(root))
}

/// The tunnel id of a record key.
pub fn id_of(key: &str) -> Option<&str> {
    let (hash, id) = key.strip_prefix(PREFIX)?.split_once(':')?;
    (hash.len() == 16 && !id.is_empty()).then_some(id)
}

fn encode(r: &Record) -> String {
    let visibility = r.visibility.map_or(UNKNOWN, Visibility::as_str);
    format!("{visibility}\t{}\t{}\t{}", u8::from(r.keep), u8::from(r.ready), r.origin)
}

fn flag(field: &str) -> Option<bool> {
    match field {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn decode(value: &str) -> Option<Record> {
    let mut fields = value.split('\t');
    let visibility = match fields.next()? {
        UNKNOWN => None,
        v => Some(Visibility::parse(v)?),
    };
    let keep = flag(fields.next()?)?;
    let ready = flag(fields.next()?)?;
    let origin = fields.next()?.to_string();
    fields.next().is_none().then_some(Record { visibility, keep, ready, origin })
}

/// The first kept tunnel for `origin` among `records` that `in_use` says no running tunnel hosts.
fn find_reusable<'a>(
    records: &'a [(String, Record)],
    origin: &str,
    in_use: impl Fn(&str) -> bool,
) -> Option<&'a (String, Record)> {
    records.iter().find(|(key, r)| r.kept() && r.origin == origin && id_of(key).is_some_and(|id| !in_use(id)))
}

fn read(key: &str) -> Option<Record> {
    decode(&storage::get(key).ok()??)
}

fn write(key: &str, record: &Record) {
    let _ = storage::set(key, &encode(record));
}

/// The records whose key starts with `prefix`; unreadable ones are skipped.
fn records(prefix: &str) -> Vec<(String, Record)> {
    let keys = storage::keys(prefix).unwrap_or_default();
    keys.into_iter().filter_map(|key| read(&key).map(|r| (key, r))).collect()
}

/// Saves the record of a tunnel that has a Dev Tunnels id: its access is `visibility` (`None`
/// when unknown), and `ready` once it went live.
pub fn save(tunnel: &Tunnel, visibility: Option<Visibility>, ready: bool) {
    let Some(id) = &tunnel.devtunnel_id else { return };
    let record = Record { visibility, keep: tunnel.keep_url, ready, origin: tunnel.target.origin() };
    write(&key(&tunnel.project, id), &record);
}

pub fn remove(key: &str) {
    let _ = storage::delete(key);
}

/// Sets whether tunnel `id` of `root` is to be kept; whether it has a record.
pub fn set_keep(root: &str, id: &str, keep: bool) -> bool {
    let key = key(root, id);
    let Some(record) = read(&key) else { return false };
    if record.keep != keep {
        write(&key, &Record { keep, ..record });
    }
    true
}

/// Whether tunnel `id` of `root` is kept: one that is not is deleted when it ends.
pub fn kept(root: &str, id: &str) -> bool {
    read(&key(root, id)).is_some_and(|r| r.kept())
}

/// A kept tunnel of `root` for `origin` to host again as `visibility`. When its access
/// changes, its visibility is unknown until it is live again: the change may stop halfway.
pub fn reuse(root: &str, origin: &str, visibility: Visibility, in_use: impl Fn(&str) -> bool) -> Option<Existing> {
    let records = records(&format!("{PREFIX}{}:", root_hash(root)));
    let (key, record) = find_reusable(&records, origin, in_use)?;
    if record.visibility != Some(visibility) {
        write(key, &Record { visibility: None, ..record.clone() });
    }
    Some(Existing { id: id_of(key)?.into(), visibility: record.visibility })
}

/// The keys of every project's tunnels that are not kept.
pub fn leftovers() -> Vec<String> {
    records(PREFIX).into_iter().filter(|(_, r)| !r.kept()).map(|(key, _)| key).collect()
}

const PORT_PREFIX: &str = "tailscale-port:";

fn port_key(root: &str, origin: &str) -> String {
    format!("{PORT_PREFIX}{}:{origin}", root_hash(root))
}

/// Remembers the HTTPS port of a kept Tailscale tunnel of `root` to `origin`.
pub fn save_port(root: &str, origin: &str, port: u16) {
    let _ = storage::set(&port_key(root, origin), &port.to_string());
}

/// The HTTPS port a kept Tailscale tunnel of `root` to `origin` used last.
pub fn kept_port(root: &str, origin: &str) -> Option<u16> {
    stored_port(&port_key(root, origin))
}

/// Forgets the HTTPS port of `root`'s tunnel to `origin`: it is no longer kept.
pub fn forget_port(root: &str, origin: &str) {
    let _ = storage::delete(&port_key(root, origin));
}

/// The HTTPS ports every project's other kept Tailscale tunnels keep: all but `root`'s to `origin`.
pub fn other_kept_ports(root: &str, origin: &str) -> Vec<u16> {
    let own = port_key(root, origin);
    let keys = storage::keys(PORT_PREFIX).unwrap_or_default();
    keys.iter().filter(|key| **key != own).filter_map(|key| stored_port(key)).collect()
}

fn stored_port(key: &str) -> Option<u16> {
    storage::get(key).ok()??.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    fn record(visibility: Option<Visibility>, keep: bool, ready: bool, origin: &str) -> Record {
        Record { visibility, keep, ready, origin: origin.into() }
    }

    #[test]
    fn key_holds_the_root_hash_and_id() {
        let k = key("/p", "abcd1234.euw");
        assert_eq!(k, format!("devtunnel:{}:abcd1234.euw", root_hash("/p")));
        assert_eq!(id_of(&k), Some("abcd1234.euw"));
        assert_ne!(key("/a", "x"), key("/b", "x"));
    }

    #[test]
    fn port_key_holds_the_root_hash_and_origin() {
        let k = port_key("/p", "http://localhost:3000");
        assert_eq!(k, format!("tailscale-port:{}:http://localhost:3000", root_hash("/p")));
        assert_eq!(id_of(&k), None);
    }

    #[test]
    fn other_kept_ports_skip_the_own_one() {
        let _host = MockHost::install().with_capabilities(&["storage"]);
        save_port("/a", "http://localhost:3000", 443);
        save_port("/a", "http://localhost:3001", 8443);
        save_port("/b", "http://localhost:3000", 10000);
        let _ = storage::set(&port_key("/c", "http://localhost:1"), "bad");
        let mut ports = other_kept_ports("/a", "http://localhost:3000");
        ports.sort_unstable();
        assert_eq!(ports, [8443, 10000]);
        assert_eq!(kept_port("/a", "http://localhost:3000"), Some(443));
        forget_port("/a", "http://localhost:3000");
        assert_eq!(kept_port("/a", "http://localhost:3000"), None);
    }

    #[test]
    fn id_of_refuses_other_keys() {
        for k in ["", "devtunnel:", "devtunnel:abc:x", "devtunnel:0000000000000000:", "last-target:0000000000000000:x"]
        {
            assert_eq!(id_of(k), None, "{k}");
        }
    }

    #[test]
    fn records_round_trip() {
        for r in [
            record(Some(Visibility::Private), false, false, "http://localhost:3000"),
            record(Some(Visibility::Tenant), true, true, "https://127.0.0.1:8443"),
            record(Some(Visibility::Public), true, false, "http://[::1]:80"),
            record(None, true, true, "http://localhost:3000"),
        ] {
            assert_eq!(decode(&encode(&r)), Some(r));
        }
        assert_eq!(
            encode(&record(Some(Visibility::Tenant), true, false, "http://localhost:5173")),
            "tenant\t1\t0\thttp://localhost:5173"
        );
        assert_eq!(encode(&record(None, true, true, "http://localhost:5173")), "unknown\t1\t1\thttp://localhost:5173");
    }

    #[test]
    fn decode_refuses_malformed_values() {
        for v in [
            "",
            "private",
            "private\t1",
            "private\t1\thttp://x",
            "secret\t1\t1\thttp://x",
            "public\tyes\t1\thttp://x",
            "public\t1\t2\thttp://x",
            "public\t1\t1\thttp://x\textra",
        ] {
            assert_eq!(decode(v), None, "{v:?}");
        }
    }

    #[test]
    fn only_kept_tunnels_that_went_live_are_kept() {
        let kept = |keep, ready| record(None, keep, ready, "http://x").kept();
        assert!(kept(true, true));
        assert!(!kept(true, false));
        assert!(!kept(false, true));
        assert!(!kept(false, false));
    }

    #[test]
    fn reuses_a_kept_tunnel_of_the_same_origin_not_in_use() {
        let k = |id: &str| key("/p", id);
        let records = vec![
            (k("a.euw"), record(Some(Visibility::Private), false, true, "http://localhost:3000")),
            (k("b.euw"), record(Some(Visibility::Tenant), true, true, "http://localhost:5173")),
            (k("n.euw"), record(Some(Visibility::Private), true, false, "http://localhost:3000")),
            (k("c.euw"), record(Some(Visibility::Public), true, true, "http://localhost:3000")),
            (k("d.euw"), record(None, true, true, "http://localhost:3000")),
        ];
        let found = |in_use: &dyn Fn(&str) -> bool| {
            find_reusable(&records, "http://localhost:3000", in_use).map(|(key, _)| id_of(key).unwrap())
        };
        assert_eq!(found(&|_| false), Some("c.euw"));
        assert_eq!(found(&|id| id == "c.euw"), Some("d.euw"));
        assert_eq!(found(&|id| id != "a.euw" && id != "n.euw"), None);
        assert!(find_reusable(&records, "https://localhost:3000", |_| false).is_none());
    }

    #[test]
    fn reusing_with_other_access_forgets_the_visibility_until_live() {
        let _host = MockHost::install().with_capabilities(&["storage"]);
        let origin = "http://localhost:3000";
        let k = key("/p", "x.euw");
        write(&k, &record(Some(Visibility::Public), true, true, origin));

        let same = reuse("/p", origin, Visibility::Public, |_| false).unwrap();
        assert_eq!((same.id.as_str(), same.visibility), ("x.euw", Some(Visibility::Public)));
        assert_eq!(read(&k), Some(record(Some(Visibility::Public), true, true, origin)));

        let other = reuse("/p", origin, Visibility::Private, |_| false).unwrap();
        assert_eq!(other.visibility, Some(Visibility::Public));
        assert_eq!(read(&k), Some(record(None, true, true, origin)), "still ready");
        assert!(kept("/p", "x.euw"));

        // Unknown access is reset again, whatever is wanted.
        assert_eq!(reuse("/p", origin, Visibility::Public, |_| false).unwrap().visibility, None);
    }

    #[test]
    fn leftovers_are_the_tunnels_not_kept() {
        let _host = MockHost::install().with_capabilities(&["storage"]);
        let origin = "http://localhost:3000";
        write(&key("/p", "kept.euw"), &record(Some(Visibility::Private), true, true, origin));
        write(&key("/p", "new.euw"), &record(Some(Visibility::Private), false, false, origin));
        write(&key("/q", "setup.euw"), &record(None, true, false, origin));
        let _ = storage::set(&key("/q", "bad.euw"), "private\t1\thttp://x");
        let mut left = leftovers();
        left.sort();
        let mut expected = vec![key("/p", "new.euw"), key("/q", "setup.euw")];
        expected.sort();
        assert_eq!(left, expected);
        assert!(kept("/p", "kept.euw"));
        assert!(!kept("/q", "setup.euw"));
        assert!(!kept("/p", "missing.euw"), "no record");
    }

    #[test]
    fn set_keep_changes_only_the_keep_flag_of_an_existing_record() {
        let _host = MockHost::install().with_capabilities(&["storage"]);
        let origin = "http://localhost:3000";
        let k = key("/p", "x.euw");
        write(&k, &record(Some(Visibility::Tenant), true, true, origin));
        assert!(set_keep("/p", "x.euw", false));
        assert_eq!(read(&k), Some(record(Some(Visibility::Tenant), false, true, origin)));
        assert!(!kept("/p", "x.euw"));
        assert!(set_keep("/p", "x.euw", true));
        assert!(kept("/p", "x.euw"));
        assert!(!set_keep("/p", "missing.euw", true));
        assert_eq!(read(&key("/p", "missing.euw")), None);
    }
}
