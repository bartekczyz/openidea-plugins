//! Deleting a batch of branches, and what to tell the user afterwards.
//! Pure: no host calls (the per-branch work is passed in).

use crate::refs::{is_object_id, is_safe_branch_name};
use openidea_plugin::Error;
use serde::{Deserialize, Serialize};

/// Names listed in a notification before "and N more".
const MAX_LISTED: usize = 10;
/// The host's limit on a notification action argument.
const MAX_ARGUMENT: usize = 64 << 10;

/// What happened to one selected branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Deleted; `sha` is the tip it pointed at, `forced` when it was force-deleted (confirmed).
    Deleted {
        name: String,
        sha: String,
        forced: bool,
    },
    /// Not fully merged and the user declined the force delete.
    Skipped {
        name: String,
    },
    Failed {
        name: String,
        reason: String,
    },
}

/// Notification texts for a finished batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Summary {
    /// Body of the Info notification; `None`: nothing to report.
    pub(crate) info: Option<String>,
    /// Body of the Error notification: one `name: reason` line per failure.
    pub(crate) error: Option<String>,
    /// `(name, sha)` of every deleted branch, for Restore.
    pub(crate) restore: Vec<(String, String)>,
}

impl Summary {
    /// Puts `line` first in the Error notification.
    pub(crate) fn prepend_error(&mut self, line: String) {
        self.error = Some(match self.error.take() {
            Some(rest) => format!("{line}\n{rest}"),
            None => line,
        });
    }
}

/// What the Restore action carries: the repository and the deleted tips.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePlan {
    pub(crate) root: String,
    pub branches: Vec<(String, String)>,
}

/// Runs `delete` for each name in order. Stops when `cancelled()` is true before a
/// branch or `delete` returns [`Error::Cancelled`]; another error fails that branch
/// only. Returns the outcomes and how many names were not processed.
pub(crate) fn run_batch(
    names: &[String],
    mut cancelled: impl FnMut() -> bool,
    mut progress: impl FnMut(usize, &str),
    mut delete: impl FnMut(&str) -> Result<Outcome, Error>,
) -> (Vec<Outcome>, usize) {
    let mut outcomes = Vec::new();
    for (i, name) in names.iter().enumerate() {
        if cancelled() {
            return (outcomes, names.len() - i);
        }
        progress(i, name);
        match delete(name) {
            Ok(outcome) => outcomes.push(outcome),
            Err(Error::Cancelled) => return (outcomes, names.len() - i),
            Err(e) => outcomes.push(Outcome::Failed { name: name.clone(), reason: e.to_string() }),
        }
    }
    (outcomes, 0)
}

/// `1 branch`, `2 branches`.
pub fn count(n: usize) -> String {
    if n == 1 { "1 branch".to_owned() } else { format!("{n} branches") }
}

/// `a, b, c`, cut after [`MAX_LISTED`] names: `…, and 3 more`.
fn name_list(names: &[String]) -> String {
    if names.len() <= MAX_LISTED {
        names.join(", ")
    } else {
        format!("{}, and {} more", names[..MAX_LISTED].join(", "), names.len() - MAX_LISTED)
    }
}

/// One line per item, cut after [`MAX_LISTED`] lines: `and 3 more`.
fn line_list(lines: &[String]) -> String {
    if lines.len() <= MAX_LISTED {
        lines.join("\n")
    } else {
        format!("{}\nand {} more", lines[..MAX_LISTED].join("\n"), lines.len() - MAX_LISTED)
    }
}

/// The notifications for a finished delete batch.
pub(crate) fn summarize(outcomes: &[Outcome], not_processed: usize) -> Summary {
    let (mut deleted, mut kept, mut failed, mut restore) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for outcome in outcomes {
        match outcome {
            Outcome::Deleted { name, sha, forced } => {
                deleted.push(if *forced { format!("{name} (forced)") } else { name.clone() });
                restore.push((name.clone(), sha.clone()));
            }
            Outcome::Skipped { name } => kept.push(name.clone()),
            Outcome::Failed { name, reason } => failed.push(format!("{name}: {reason}")),
        }
    }
    let mut info = Vec::new();
    if !deleted.is_empty() {
        info.push(format!("Deleted {}: {}", count(deleted.len()), name_list(&deleted)));
    }
    if !kept.is_empty() {
        info.push(format!("Kept {} not fully merged: {}", count(kept.len()), name_list(&kept)));
    }
    if not_processed > 0 {
        info.push(format!("Cancelled; {} not processed.", count(not_processed)));
    }
    Summary {
        info: (!info.is_empty()).then(|| info.join("\n")),
        error: (!failed.is_empty()).then(|| line_list(&failed)),
        restore,
    }
}

/// The notifications for a finished restore.
pub(crate) fn summarize_restore(restored: &[String], failed: &[(String, String)]) -> Summary {
    let failed: Vec<String> = failed.iter().map(|(name, reason)| format!("{name}: {reason}")).collect();
    Summary {
        info: (!restored.is_empty()).then(|| format!("Restored {}: {}", count(restored.len()), name_list(restored))),
        error: (!failed.is_empty()).then(|| line_list(&failed)),
        restore: Vec::new(),
    }
}

/// The Restore action argument; `None` when it would exceed [`MAX_ARGUMENT`].
pub(crate) fn encode_restore(plan: &RestorePlan) -> Option<String> {
    let json = serde_json::to_string(plan).ok()?;
    (json.len() <= MAX_ARGUMENT).then_some(json)
}

/// Reads and validates a Restore action argument.
pub(crate) fn decode_restore(arg: &str) -> Result<RestorePlan, String> {
    let plan: RestorePlan = serde_json::from_str(arg).map_err(|e| format!("invalid restore data: {e}"))?;
    if plan.root.is_empty() {
        return Err("invalid restore data: no repository".into());
    }
    if plan.branches.is_empty() {
        return Err("nothing to restore".into());
    }
    if let Some((name, _)) = plan.branches.iter().find(|(name, sha)| !is_safe_branch_name(name) || !is_object_id(sha)) {
        return Err(format!("invalid restore data for branch {name:?}"));
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn deleted(name: &str, forced: bool) -> Outcome {
        Outcome::Deleted { name: name.into(), sha: SHA.into(), forced }
    }

    #[test]
    fn batch_runs_every_branch_in_order() {
        let mut seen = Vec::new();
        let (outcomes, left) =
            run_batch(&names(&["a", "b"]), || false, |i, n| seen.push((i, n.to_owned())), |n| Ok(deleted(n, false)));
        assert_eq!(outcomes, vec![deleted("a", false), deleted("b", false)]);
        assert_eq!(left, 0);
        assert_eq!(seen, vec![(0, "a".to_owned()), (1, "b".to_owned())]);
    }

    #[test]
    fn batch_stops_when_cancelled() {
        let mut checks = 0;
        let (outcomes, left) = run_batch(
            &names(&["a", "b", "c"]),
            || {
                checks += 1;
                checks > 1
            },
            |_, _| {},
            |n| Ok(deleted(n, false)),
        );
        assert_eq!(outcomes, vec![deleted("a", false)]);
        assert_eq!(left, 2);
    }

    #[test]
    fn batch_stops_on_a_cancelled_call_and_records_other_errors() {
        let (outcomes, left) = run_batch(
            &names(&["a", "b", "c"]),
            || false,
            |_, _| {},
            |n| match n {
                "a" => Err(Error::Denied("process:git".into())),
                "b" => Err(Error::Cancelled),
                _ => Ok(deleted(n, false)),
            },
        );
        assert_eq!(
            outcomes,
            vec![Outcome::Failed { name: "a".into(), reason: "permission denied: process:git is not granted".into() }]
        );
        assert_eq!(left, 2);
    }

    #[test]
    fn counts_and_lists() {
        assert_eq!(count(1), "1 branch");
        assert_eq!(count(0), "0 branches");
        assert_eq!(count(3), "3 branches");
        assert_eq!(name_list(&names(&["a", "b"])), "a, b");
        let many: Vec<String> = (1..=12).map(|i| format!("b{i}")).collect();
        assert_eq!(name_list(&many), "b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, and 2 more");
    }

    #[test]
    fn summarizes_a_mixed_batch() {
        let outcomes = vec![
            deleted("a", false),
            deleted("b", true),
            Outcome::Skipped { name: "c".into() },
            Outcome::Failed { name: "d".into(), reason: "error: boom".into() },
        ];
        let summary = summarize(&outcomes, 2);
        assert_eq!(
            summary.info.as_deref(),
            Some(
                "Deleted 2 branches: a, b (forced)\nKept 1 branch not fully merged: c\nCancelled; 2 branches not processed."
            )
        );
        assert_eq!(summary.error.as_deref(), Some("d: error: boom"));
        assert_eq!(summary.restore, vec![("a".to_owned(), SHA.to_owned()), ("b".to_owned(), SHA.to_owned())]);
    }

    #[test]
    fn prepends_an_error_line() {
        let mut summary = Summary::default();
        summary.prepend_error("first".into());
        assert_eq!(summary.error.as_deref(), Some("first"));
        summary.prepend_error("zeroth".into());
        assert_eq!(summary.error.as_deref(), Some("zeroth\nfirst"));
    }

    #[test]
    fn summarizes_nothing() {
        assert_eq!(summarize(&[], 0), Summary::default());
    }

    #[test]
    fn caps_failure_lines() {
        let outcomes: Vec<Outcome> =
            (1..=11).map(|i| Outcome::Failed { name: format!("b{i}"), reason: "x".into() }).collect();
        let error = summarize(&outcomes, 0).error.unwrap();
        assert_eq!(error.lines().count(), 11);
        assert!(error.ends_with("b10: x\nand 1 more"), "{error}");
    }

    #[test]
    fn summarizes_a_restore() {
        let summary = summarize_restore(&names(&["a", "b"]), &[("c".into(), "fatal: exists".into())]);
        assert_eq!(summary.info.as_deref(), Some("Restored 2 branches: a, b"));
        assert_eq!(summary.error.as_deref(), Some("c: fatal: exists"));
        assert_eq!(summarize_restore(&[], &[]), Summary::default());
    }

    #[test]
    fn restore_plan_round_trips() {
        let plan = RestorePlan { root: "/repo".into(), branches: vec![("feature/x".into(), SHA.into())] };
        let arg = encode_restore(&plan).unwrap();
        assert_eq!(arg, format!(r#"{{"root":"/repo","branches":[["feature/x","{SHA}"]]}}"#));
        assert_eq!(decode_restore(&arg), Ok(plan));
    }

    #[test]
    fn restore_plan_accepts_names_with_unicode_spaces() {
        let plan = RestorePlan { root: "/repo".into(), branches: vec![("fix\u{a0}it".into(), SHA.into())] };
        assert_eq!(decode_restore(&encode_restore(&plan).unwrap()), Ok(plan));
    }

    #[test]
    fn oversized_restore_plan_is_dropped() {
        let branches = (0..2000).map(|i| (format!("feature/branch-{i}"), SHA.to_owned())).collect();
        assert_eq!(encode_restore(&RestorePlan { root: "/repo".into(), branches }), None);
    }

    #[test]
    fn rejects_bad_restore_data() {
        assert!(decode_restore("").is_err());
        assert!(decode_restore("{}").is_err());
        assert!(
            decode_restore(r#"{"root":"","branches":[["a","0123456789abcdef0123456789abcdef01234567"]]}"#).is_err()
        );
        assert_eq!(decode_restore(r#"{"root":"/r","branches":[]}"#), Err("nothing to restore".into()));
        assert!(decode_restore(&format!(r#"{{"root":"/r","branches":[["-D","{SHA}"]]}}"#)).is_err());
        assert!(decode_restore(r#"{"root":"/r","branches":[["a","HEAD"]]}"#).is_err());
    }
}
