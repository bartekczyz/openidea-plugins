//! The branch list shown in the view, its selection, and which repository to use.
//! Pure: no host calls.

use crate::messages::{SELECT_ALL, SELECT_NONE};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Whether, and how, a branch is merged into HEAD.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Merged {
    No,
    /// Reachable from HEAD (not listed by `--no-merged=HEAD`): `git branch -d` deletes it.
    Ancestor,
    /// Not reachable, but its changes are on HEAD as one commit (a squash merge), or it
    /// changes nothing: `git branch -d` refuses it, a force delete is safe.
    Squashed,
}

/// One branch offered for deletion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchRow {
    pub name: String,
    pub merged: Merged,
    pub(crate) checked: bool,
    /// Checked out in a worktree whose folder is gone; deleting needs `git worktree prune`.
    pub stale_worktree: bool,
}

/// A loaded branch list of one repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Session {
    pub(crate) root: String,
    pub(crate) rows: Vec<BranchRow>,
}

/// The session as text for the plugin's storage.
pub(crate) fn encode_session(session: &Session) -> String {
    serde_json::to_string(session).expect("a session always serializes")
}

/// A session read back from [`encode_session`] text; `None` when it is unreadable.
pub(crate) fn decode_session(text: &str) -> Option<Session> {
    serde_json::from_str(text).ok()
}

/// Rows for `names`, sorted and de-duplicated; merged ones (by ancestry, or squashed
/// among the `unmerged`) start checked.
pub(crate) fn build_rows(
    mut names: Vec<String>,
    unmerged: &BTreeSet<String>,
    squashed: &BTreeSet<String>,
    stale_worktrees: &BTreeSet<String>,
) -> Vec<BranchRow> {
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let merged = match (unmerged.contains(&name), squashed.contains(&name)) {
                (false, _) => Merged::Ancestor,
                (true, true) => Merged::Squashed,
                (true, false) => Merged::No,
            };
            let stale_worktree = stale_worktrees.contains(&name);
            BranchRow { name, merged, checked: merged != Merged::No, stale_worktree }
        })
        .collect()
}

/// A checked row needs `git worktree prune` before it can be deleted.
pub(crate) fn any_checked_stale_worktree(rows: &[BranchRow]) -> bool {
    rows.iter().any(|r| r.checked && r.stale_worktree)
}

/// Names of the rows merged by a squash merge.
pub(crate) fn squashed_names(rows: &[BranchRow]) -> BTreeSet<String> {
    rows.iter().filter(|r| r.merged == Merged::Squashed).map(|r| r.name.clone()).collect()
}

/// Every row is checked (false for no rows).
fn all_checked(rows: &[BranchRow]) -> bool {
    !rows.is_empty() && rows.iter().all(|r| r.checked)
}

/// Label of the select-all toggle.
pub(crate) fn toggle_all_label(rows: &[BranchRow]) -> &'static str {
    if all_checked(rows) { SELECT_NONE } else { SELECT_ALL }
}

/// Checks every row, or unchecks every row when all are checked.
pub(crate) fn toggle_all(rows: &mut [BranchRow]) {
    let target = !all_checked(rows);
    for row in rows {
        row.checked = target;
    }
}

/// Sets one row; `false` when `index` is out of range.
pub(crate) fn set_checked(rows: &mut [BranchRow], index: usize, checked: bool) -> bool {
    match rows.get_mut(index) {
        Some(row) => {
            row.checked = checked;
            true
        }
        None => false,
    }
}

/// Names of the checked rows, in row order.
pub(crate) fn checked_names(rows: &[BranchRow]) -> Vec<String> {
    rows.iter().filter(|r| r.checked).map(|r| r.name.clone()).collect()
}

pub(crate) fn checked_count(rows: &[BranchRow]) -> usize {
    rows.iter().filter(|r| r.checked).count()
}

/// The view's status line.
pub(crate) fn status_text(rows: &[BranchRow], root: &str) -> String {
    format!("{} of {} selected · {}", checked_count(rows), rows.len(), root)
}

/// Form field key of row `index`.
pub(crate) fn row_key(index: usize) -> String {
    format!("row:{index}")
}

/// Row index of a form field key made by [`row_key`].
pub(crate) fn parse_row_key(key: &str) -> Option<usize> {
    key.strip_prefix("row:")?.parse().ok()
}

/// The deepest root that is `path` or contains it (`/` or `\` separated).
fn repo_containing<'a>(roots: &'a [String], path: &str) -> Option<&'a str> {
    roots
        .iter()
        .map(String::as_str)
        .filter(|root| contains(root, path))
        .max_by_key(|root| root.trim_end_matches(['/', '\\']).len())
}

fn contains(root: &str, path: &str) -> bool {
    let root = root.trim_end_matches(['/', '\\']);
    path.strip_prefix(root).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
}

/// The repository to clean: the only one; else the one containing the file the
/// command was run on; else the one containing the project root; else none.
pub(crate) fn select_repository(roots: &[String], context_path: Option<&str>, project_root: &str) -> Option<String> {
    match roots {
        [] => None,
        [only] => Some(only.clone()),
        _ => context_path
            .and_then(|path| repo_containing(roots, path))
            .or_else(|| repo_containing(roots, project_root))
            .map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, merged: bool, checked: bool) -> BranchRow {
        let merged = if merged { Merged::Ancestor } else { Merged::No };
        BranchRow { name: name.into(), merged, checked, stale_worktree: false }
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn builds_sorted_rows_with_merged_ones_checked() {
        let unmerged: BTreeSet<String> = ["b".to_owned(), "d".to_owned()].into();
        let squashed: BTreeSet<String> = ["d".to_owned()].into();
        let stale: BTreeSet<String> = ["c".to_owned()].into();
        let rows = build_rows(strings(&["c", "b", "a", "c", "d"]), &unmerged, &squashed, &stale);
        let squash = BranchRow { name: "d".into(), merged: Merged::Squashed, checked: true, stale_worktree: false };
        let in_stale = BranchRow { stale_worktree: true, ..row("c", true, true) };
        assert_eq!(rows, vec![row("a", true, true), row("b", false, false), in_stale, squash]);
        assert_eq!(squashed_names(&rows).into_iter().collect::<Vec<_>>(), vec!["d"]);
    }

    #[test]
    fn toggle_label_follows_the_selection() {
        assert_eq!(toggle_all_label(&[]), "Select all");
        assert_eq!(toggle_all_label(&[row("a", true, true)]), "Select none");
        assert_eq!(toggle_all_label(&[row("a", true, true), row("b", false, false)]), "Select all");
    }

    #[test]
    fn toggle_all_checks_then_unchecks() {
        let mut rows = vec![row("a", true, true), row("b", false, false)];
        toggle_all(&mut rows);
        assert!(rows.iter().all(|r| r.checked));
        toggle_all(&mut rows);
        assert!(rows.iter().all(|r| !r.checked));
    }

    #[test]
    fn sets_single_rows() {
        let mut rows = vec![row("a", true, true), row("b", false, false)];
        assert!(set_checked(&mut rows, 1, true));
        assert!(set_checked(&mut rows, 0, false));
        assert!(!set_checked(&mut rows, 2, true));
        assert_eq!(checked_names(&rows), vec!["b"]);
        assert_eq!(checked_count(&rows), 1);
    }

    #[test]
    fn finds_checked_rows_with_stale_worktrees() {
        let stale = |name: &str, checked: bool| BranchRow { stale_worktree: true, ..row(name, true, checked) };
        assert!(!any_checked_stale_worktree(&[row("a", true, true)]));
        assert!(!any_checked_stale_worktree(&[stale("a", false), row("b", true, true)]));
        assert!(any_checked_stale_worktree(&[row("a", true, true), stale("b", true)]));
    }

    #[test]
    fn status_line() {
        let rows = vec![row("a", true, true), row("b", false, false)];
        assert_eq!(status_text(&rows, "/repo"), "1 of 2 selected · /repo");
    }

    #[test]
    fn row_keys_round_trip() {
        assert_eq!(row_key(7), "row:7");
        assert_eq!(parse_row_key("row:7"), Some(7));
        assert_eq!(parse_row_key("row:x"), None);
        assert_eq!(parse_row_key("header"), None);
    }

    #[test]
    fn sessions_round_trip_through_storage_text() {
        let session = Session { root: "/repo".into(), rows: vec![row("a", true, false), row("b/ü", false, true)] };
        assert_eq!(decode_session(&encode_session(&session)), Some(session));
        let empty = Session { root: "/r".into(), rows: vec![] };
        assert_eq!(decode_session(&encode_session(&empty)), Some(empty));
    }

    #[test]
    fn unreadable_session_text_is_no_session() {
        assert_eq!(decode_session(""), None);
        assert_eq!(decode_session("{not json"), None);
        assert_eq!(decode_session(r#"{"root":"/r"}"#), None);
        assert_eq!(decode_session(r#"{"root":"/r","rows":[{"name":"a"}]}"#), None);
    }

    #[test]
    fn finds_the_deepest_containing_root() {
        let roots = strings(&["/work", "/work/app", "/work/app-old/"]);
        assert_eq!(repo_containing(&roots, "/work/app/src/main.rs"), Some("/work/app"));
        assert_eq!(repo_containing(&roots, "/work/app"), Some("/work/app"));
        assert_eq!(repo_containing(&roots, "/work/app-old/x"), Some("/work/app-old/"));
        assert_eq!(repo_containing(&roots, "/work/apple"), Some("/work"));
        assert_eq!(repo_containing(&roots, "/elsewhere"), None);
        let windows = strings(&["C:\\src\\repo"]);
        assert_eq!(repo_containing(&windows, "C:\\src\\repo\\a.rs"), Some("C:\\src\\repo"));
    }

    #[test]
    fn selects_the_repository_like_the_original() {
        let one = strings(&["/a"]);
        assert_eq!(select_repository(&[], Some("/a/x"), "/a"), None);
        assert_eq!(select_repository(&one, None, "/elsewhere"), Some("/a".into()), "single repo wins");
        let two = strings(&["/p", "/p/sub"]);
        assert_eq!(select_repository(&two, Some("/p/sub/f.rs"), "/p"), Some("/p/sub".into()), "context file");
        assert_eq!(select_repository(&two, Some("/outside/f.rs"), "/p"), Some("/p".into()), "project root");
        assert_eq!(select_repository(&two, None, "/p/sub/deeper"), Some("/p/sub".into()));
        let siblings = strings(&["/p/a", "/p/b"]);
        assert_eq!(select_repository(&siblings, None, "/p"), None, "ambiguous");
    }
}
