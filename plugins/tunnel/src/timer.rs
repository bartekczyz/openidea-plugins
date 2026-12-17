//! Timer ids: one poll timer per project, derived from its root.

const POLL_PREFIX: &str = "poll:";

/// The FNV-1a 64 hash of the root as 16 lowercase hex digits.
pub fn root_hash(root: &str) -> String {
    let hash = root.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

/// `poll:<root hash>:<tunnel id>`: each tunnel has its own timer, so the timer
/// belongs to the same window as the tunnel's child.
pub fn poll_timer_id(root: &str, tunnel_id: &str) -> String {
    format!("{POLL_PREFIX}{}:{tunnel_id}", root_hash(root))
}

pub fn is_poll_timer(id: &str) -> bool {
    id.starts_with(POLL_PREFIX)
}

/// The tunnel a poll timer belongs to.
pub fn timer_tunnel(id: &str) -> Option<&str> {
    let (hash, tunnel_id) = id.strip_prefix(POLL_PREFIX)?.split_once(':')?;
    (hash.len() == 16 && !tunnel_id.is_empty()).then_some(tunnel_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_is_stable() {
        assert_eq!(poll_timer_id("", "t1"), "poll:cbf29ce484222325:t1");
        assert_eq!(poll_timer_id("a", "t12"), "poll:af63dc4c8601ec8c:t12");
    }

    #[test]
    fn hash_is_the_id_middle() {
        assert_eq!(root_hash("a"), "af63dc4c8601ec8c");
    }

    #[test]
    fn roots_and_tunnels_differ() {
        assert_ne!(poll_timer_id("/a", "t1"), poll_timer_id("/b", "t1"));
        assert_ne!(poll_timer_id("/a", "t1"), poll_timer_id("/a", "t2"));
    }

    #[test]
    fn id_is_short() {
        assert_eq!(poll_timer_id(&"x".repeat(5000), "t1").len(), "poll:".len() + 16 + ":t1".len());
        assert!(poll_timer_id("/p", "t18446744073709551615").len() <= 128);
    }

    #[test]
    fn recognises_poll_ids() {
        assert!(is_poll_timer(&poll_timer_id("/p", "t1")));
        assert!(!is_poll_timer("other"));
    }

    #[test]
    fn parses_the_tunnel_id() {
        assert_eq!(timer_tunnel(&poll_timer_id("/p", "t7")), Some("t7"));
        assert_eq!(timer_tunnel("poll:0000000000000000:t1"), Some("t1"));
    }

    #[test]
    fn refuses_other_ids() {
        for id in ["", "other", "poll:", "poll:abc", "poll:0000000000000000", "poll:0000000000000000:", "poll:12:t1"] {
            assert_eq!(timer_tunnel(id), None, "{id}");
        }
    }
}
