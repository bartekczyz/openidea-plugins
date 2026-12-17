//! The Dev Tunnels tunnels the plugin created, in storage:
//! `devtunnel:<root hash>:<tunnel id>` -> `<visibility>\t<keep 0|1>\t<target origin>`.

use crate::devtunnel::Existing;
use crate::timer::root_hash;
use crate::tunnel::{Tunnel, Visibility};
use openidea_plugin::host::storage;

const PREFIX: &str = "devtunnel:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub visibility: Visibility,
    pub keep: bool,
    pub origin: String,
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
    format!("{}\t{}\t{}", r.visibility.as_str(), u8::from(r.keep), r.origin)
}

fn decode(value: &str) -> Option<Record> {
    let mut fields = value.split('\t');
    let visibility = Visibility::parse(fields.next()?)?;
    let keep = match fields.next()? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    let origin = fields.next()?.to_string();
    fields.next().is_none().then_some(Record { visibility, keep, origin })
}

/// The first kept tunnel for `origin` among `records` that `in_use` says no running tunnel hosts.
fn find_reusable(records: &[(String, Record)], origin: &str, in_use: impl Fn(&str) -> bool) -> Option<Existing> {
    records.iter().find_map(|(key, r)| {
        let id = id_of(key)?;
        (r.keep && r.origin == origin && !in_use(id)).then(|| Existing { id: id.into(), visibility: r.visibility })
    })
}

/// The records whose key starts with `prefix`; unreadable ones are skipped.
fn records(prefix: &str) -> Vec<(String, Record)> {
    let keys = storage::keys(prefix).unwrap_or_default();
    let read = |key: String| Some((key.clone(), decode(&storage::get(&key).ok()??)?));
    keys.into_iter().filter_map(read).collect()
}

/// Saves the record of a tunnel that has a Dev Tunnels id, as having `visibility`.
pub fn save(tunnel: &Tunnel, visibility: Visibility) {
    let Some(id) = &tunnel.devtunnel_id else { return };
    let record = Record { visibility, keep: tunnel.keep_url, origin: tunnel.target.origin() };
    let _ = storage::set(&key(&tunnel.project, id), &encode(&record));
}

pub fn remove(key: &str) {
    let _ = storage::delete(key);
}

/// A kept tunnel of `root` for `origin` to host again.
pub fn reusable(root: &str, origin: &str, in_use: impl Fn(&str) -> bool) -> Option<Existing> {
    find_reusable(&records(&format!("{PREFIX}{}:", root_hash(root))), origin, in_use)
}

/// The keys of every project's tunnels that are not kept.
pub fn unkept() -> Vec<String> {
    records(PREFIX).into_iter().filter(|(_, r)| !r.keep).map(|(key, _)| key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(visibility: Visibility, keep: bool, origin: &str) -> Record {
        Record { visibility, keep, origin: origin.into() }
    }

    #[test]
    fn key_holds_the_root_hash_and_id() {
        let k = key("/p", "abcd1234.euw");
        assert_eq!(k, format!("devtunnel:{}:abcd1234.euw", root_hash("/p")));
        assert_eq!(id_of(&k), Some("abcd1234.euw"));
        assert_ne!(key("/a", "x"), key("/b", "x"));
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
            record(Visibility::Private, false, "http://localhost:3000"),
            record(Visibility::Tenant, true, "https://127.0.0.1:8443"),
            record(Visibility::Public, true, "http://[::1]:80"),
        ] {
            assert_eq!(decode(&encode(&r)), Some(r));
        }
        assert_eq!(
            encode(&record(Visibility::Tenant, true, "http://localhost:5173")),
            "tenant\t1\thttp://localhost:5173"
        );
    }

    #[test]
    fn decode_refuses_malformed_values() {
        for v in
            ["", "private", "private\t1", "secret\t1\thttp://x", "public\tyes\thttp://x", "public\t1\thttp://x\textra"]
        {
            assert_eq!(decode(v), None, "{v:?}");
        }
    }

    #[test]
    fn reuses_a_kept_tunnel_of_the_same_origin_not_in_use() {
        let k = |id: &str| key("/p", id);
        let records = vec![
            (k("a.euw"), record(Visibility::Private, false, "http://localhost:3000")),
            (k("b.euw"), record(Visibility::Tenant, true, "http://localhost:5173")),
            (k("c.euw"), record(Visibility::Public, true, "http://localhost:3000")),
            (k("d.euw"), record(Visibility::Private, true, "http://localhost:3000")),
        ];
        let found = find_reusable(&records, "http://localhost:3000", |_| false).unwrap();
        assert_eq!((found.id.as_str(), found.visibility), ("c.euw", Visibility::Public));
        let found = find_reusable(&records, "http://localhost:3000", |id| id == "c.euw").unwrap();
        assert_eq!(found.id, "d.euw");
        assert!(find_reusable(&records, "http://localhost:3000", |id| id != "a.euw").is_none());
        assert!(find_reusable(&records, "https://localhost:3000", |_| false).is_none());
    }
}
