//! Timer ids: one poll timer per project, derived from its root.

const POLL_PREFIX: &str = "poll:";

/// `poll:` plus the FNV-1a 64 hash of the root as 16 lowercase hex digits.
pub fn poll_timer_id(root: &str) -> String {
    let hash = root.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{POLL_PREFIX}{hash:016x}")
}

pub fn is_poll_timer(id: &str) -> bool {
    id.starts_with(POLL_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_is_stable() {
        assert_eq!(poll_timer_id(""), "poll:cbf29ce484222325");
        assert_eq!(poll_timer_id("a"), "poll:af63dc4c8601ec8c");
    }

    #[test]
    fn roots_differ() {
        assert_ne!(poll_timer_id("/a"), poll_timer_id("/b"));
    }

    #[test]
    fn id_is_short() {
        assert_eq!(poll_timer_id(&"x".repeat(5000)).len(), "poll:".len() + 16);
        assert!(poll_timer_id("/p").len() <= 128);
    }

    #[test]
    fn recognises_poll_ids() {
        assert!(is_poll_timer(&poll_timer_id("/p")));
        assert!(!is_poll_timer("other"));
    }
}
