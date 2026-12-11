//! Deleting the selected branches (MockHost).

mod common;

use common::*;
use git_branch_cleaner::{BranchCleaner, COMMAND_DELETE_OLD_BRANCHES, VIEW};
use openidea_plugin::mock::{MockHost, Notification};
use openidea_plugin::views::{ViewEvent, Views};
use openidea_plugin::{NotificationAction, NotificationLevel, Plugin};

fn opened(git: FakeGit) -> (MockHost, std::rc::Rc<std::cell::RefCell<FakeGit>>, BranchCleaner) {
    let (host, git) = install(git);
    let mut plugin = BranchCleaner::default();
    plugin.run_command(COMMAND_DELETE_OLD_BRANCHES, &host.invocation(), None).unwrap();
    (host, git, plugin)
}

fn press(plugin: &mut BranchCleaner, host: &MockHost, button: &str) {
    plugin.handle(VIEW, ViewEvent::Button(button.into()), &host.invocation()).unwrap();
}

fn check(plugin: &mut BranchCleaner, host: &MockHost, index: usize, checked: bool) {
    let event = ViewEvent::Field(format!("row:{index}"), checked.to_string());
    plugin.handle(VIEW, event, &host.invocation()).unwrap();
}

/// git calls other than the (re)loads.
fn deleting_calls(host: &MockHost) -> Vec<Vec<String>> {
    let loading = |c: &Vec<String>| {
        matches!(c[0].as_str(), "version" | "for-each-ref" | "diff" | "log" | "patch-id")
            || c[..2] == ["merge-base", "HEAD"]
            || c[..2] == ["worktree", "list"]
    };
    git_calls(host).into_iter().filter(|c| !loading(c)).collect()
}

fn calls(items: &[&[&str]]) -> Vec<Vec<String>> {
    items.iter().map(|c| c.iter().map(|s| (*s).to_owned()).collect()).collect()
}

// `fake_sha` of each name, spelled out so a swapped or misderived tip is caught.
const GONE_SHA: &str = "00000000000000000000000000000000676f6e65";
const ZETA_SHA: &str = "000000000000000000000000000000007a657461";
const ALPHA_SHA: &str = "000000000000000000000000000000616c706861";

#[test]
fn deletes_merged_branches_with_a_safe_delete() {
    let (host, git, mut plugin) = opened(sample());

    press(&mut plugin, &host, "delete");

    assert_eq!(
        deleting_calls(&host),
        calls(&[
            &["rev-parse", "--verify", "--quiet", "refs/heads/gone"],
            &delete("-d", "gone"),
            &["rev-parse", "--verify", "--quiet", "refs/heads/zeta"],
            &delete("-d", "zeta"),
        ])
    );
    let notes = host.notifications_with_actions();
    assert_eq!(notes.len(), 1);
    assert_eq!(
        notes[0].notification,
        Notification {
            level: NotificationLevel::Info,
            title: "Delete Old Branches".into(),
            body: "Deleted 2 branches: gone, zeta".into(),
        }
    );
    assert_eq!(
        notes[0].actions,
        vec![
            NotificationAction::new("Restore", "restore-branches")
                .argument(format!(r#"{{"root":"/repo","branches":[["gone","{GONE_SHA}"],["zeta","{ZETA_SHA}"]]}}"#))
        ]
    );
    let titles: Vec<String> = host.tasks().into_iter().map(|t| t.title).collect();
    assert_eq!(titles, vec!["Loading branch info...", "Deleting branches...", "Loading branch info..."]);
    assert_eq!(host.tasks()[1].reports, vec![(0, Some(2), Some("gone".into())), (1, Some(2), Some("zeta".into()))]);
    assert!(git.borrow().branches.iter().all(|b| b.name != "gone" && b.name != "zeta"));
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false)]), "reloaded after deleting");
}

#[test]
fn an_unmerged_branch_is_force_deleted_after_confirmation() {
    let (host, _git, mut plugin) = opened(sample());
    check(&mut plugin, &host, 0, true);
    host.answer_next_prompt(Some(&["ok"]));

    press(&mut plugin, &host, "delete");

    assert_eq!(
        deleting_calls(&host)[..6],
        calls(&[
            &["rev-parse", "--verify", "--quiet", "refs/heads/alpha"],
            &delete("-d", "alpha"),
            &["merge-base", "--is-ancestor", ALPHA_SHA, "HEAD"],
            &delete("-d", "alpha"),
            &["update-ref", "--no-deref", "-d", "refs/heads/alpha", ALPHA_SHA],
            &["config", "--remove-section", "branch.alpha"],
        ])[..]
    );
    let body = &host.notifications()[0].body;
    assert_eq!(body, "Deleted 3 branches: alpha (forced), gone, zeta");
    assert!(host.notifications_with_actions()[0].actions[0].argument.as_deref().unwrap().contains(ALPHA_SHA));
    assert_eq!(rows(&mut plugin, &host), Err("No local branches without a tracked branch.".into()));
}

#[test]
fn a_declined_force_delete_keeps_the_branch() {
    let (host, git, mut plugin) = opened(sample());
    check(&mut plugin, &host, 0, true);
    // No scripted answer: the confirmation is dismissed.

    press(&mut plugin, &host, "delete");

    assert!(!deleting_calls(&host).iter().any(|c| c[0] == "update-ref"));
    assert_eq!(host.notifications()[0].body, "Deleted 2 branches: gone, zeta\nKept 1 branch not fully merged: alpha");
    assert!(git.borrow().branches.iter().any(|b| b.name == "alpha"));
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false)]));
}

#[test]
fn other_git_failures_are_reported_without_forcing() {
    let (host, _git, mut plugin) = opened(FakeGit {
        delete_error: Some(("zeta".into(), "error: cannot lock ref 'refs/heads/zeta'".into())),
        ..sample()
    });

    press(&mut plugin, &host, "delete");

    assert_eq!(
        deleting_calls(&host)[2..],
        calls(&[
            &["rev-parse", "--verify", "--quiet", "refs/heads/zeta"],
            &delete("-d", "zeta"),
            &["merge-base", "--is-ancestor", ZETA_SHA, "HEAD"],
        ])[..]
    );
    assert_eq!(
        host.notifications(),
        vec![
            Notification {
                level: NotificationLevel::Info,
                title: "Delete Old Branches".into(),
                body: "Deleted 1 branch: gone".into()
            },
            Notification {
                level: NotificationLevel::Error,
                title: "Branch Deletion Failed".into(),
                body: "zeta: error: cannot lock ref 'refs/heads/zeta'".into()
            },
        ]
    );
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false), row("zeta", true)]));
}

#[test]
fn nothing_checked_deletes_nothing() {
    let (host, _git, mut plugin) = opened(sample());
    check(&mut plugin, &host, 1, false);
    check(&mut plugin, &host, 2, false);

    press(&mut plugin, &host, "delete");

    assert!(deleting_calls(&host).is_empty());
    assert!(host.notifications().is_empty());
    assert_eq!(host.tasks().len(), 1, "only the initial load");
}

#[test]
fn a_squash_merged_branch_is_deleted_without_asking() {
    let mut git = sample();
    git.branches.retain(|b| b.name != "gone" && b.name != "zeta");
    git.branches.push(branch("squashed").squashed());
    let (host, git, mut plugin) = opened(git);
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false), row("squashed", true)]));
    // No scripted answer: a confirmation would be declined.

    let before = host.process_runs().len();

    press(&mut plugin, &host, "delete");

    assert_eq!(
        batch_calls(&host, before),
        [
            pinned_start("squashed"),
            pinned_squash_check("squashed"),
            pinned_head_patch_ids("squashed"),
            calls(&[
                &delete("-d", "squashed"),
                &LIST_WORKTREES,
                &["update-ref", "--no-deref", "-d", "refs/heads/squashed", &fake_sha("squashed")],
                &["config", "--remove-section", "branch.squashed"],
            ]),
        ]
        .concat(),
        "re-checked against the repository as it is now"
    );
    assert_eq!(host.notifications()[0].body, "Deleted 1 branch: squashed");
    assert!(
        host.notifications_with_actions()[0].actions[0].argument.as_deref().unwrap().contains(&fake_sha("squashed"))
    );
    assert!(git.borrow().branches.iter().all(|b| b.name != "squashed"));
}

/// `git branch <flag> <name>`, printing the deleted tip in full.
fn delete<'a>(flag: &'a str, name: &'a str) -> [&'a str; 5] {
    ["-c", "core.abbrev=40", "branch", flag, name]
}

const LIST_WORKTREES: [&str; 4] = ["worktree", "list", "--porcelain", "-z"];

#[test]
fn a_merged_branch_moved_before_deleting_is_restored_where_it_was_deleted() {
    let (host, git, mut plugin) = opened(sample());
    // Moves to another commit HEAD reaches right after its tip was read.
    git.borrow_mut().advance_after = Some(("rev-parse".into(), "gone".into(), true));

    press(&mut plugin, &host, "delete");

    let moved = fake_sha("advanced");
    assert!(git.borrow().branches.iter().all(|b| b.name != "gone"));
    let notes = host.notifications_with_actions();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].notification.body, "Deleted 2 branches: gone, zeta");
    assert_eq!(
        notes[0].actions[0].argument.as_deref(),
        Some(format!(r#"{{"root":"/repo","branches":[["gone","{moved}"],["zeta","{ZETA_SHA}"]]}}"#).as_str()),
        "Restore re-creates the tip git deleted"
    );
}

#[test]
fn a_merged_branch_checked_out_since_listing_is_kept() {
    let (host, git, mut plugin) = opened(sample());
    git.borrow_mut().branches.iter_mut().find(|b| b.name == "gone").unwrap().worktree = "/repo-new".into();

    press(&mut plugin, &host, "delete");

    assert!(git.borrow().branches.iter().any(|b| b.name == "gone"));
    assert!(deleting_calls(&host).iter().all(|c| c[0] != "update-ref" && c[0] != "merge-base"), "never forced");
    assert_eq!(
        host.notifications()[1].body,
        "gone: error: cannot delete branch 'gone' used by worktree at '/repo-new'"
    );
}

/// The tip, the merge check and HEAD, before a squash-merged branch is proven again.
fn pinned_start(name: &str) -> Vec<Vec<String>> {
    let full = format!("refs/heads/{name}");
    calls(&[
        &["rev-parse", "--verify", "--quiet", &full],
        &delete("-d", name),
        &LIST_WORKTREES,
        &["merge-base", "--is-ancestor", &fake_sha(name), "HEAD"],
        &["rev-parse", "--verify", "--quiet", "HEAD"],
    ])
}

#[test]
fn a_branch_moved_during_the_squash_check_is_kept() {
    let mut git = sample();
    git.branches.retain(|b| b.name != "gone" && b.name != "zeta");
    git.branches.push(branch("squashed").squashed());
    let (host, git, mut plugin) = opened(git);
    // Another process commits to the branch while HEAD's log is read.
    git.borrow_mut().advance_after = Some(("log".into(), "squashed".into(), false));

    press(&mut plugin, &host, "delete");

    let (moved, old) = (fake_sha("advanced"), fake_sha("squashed"));
    assert!(git.borrow().branches.iter().any(|b| b.name == "squashed" && b.sha == moved), "never deleted");
    let notes = host.notifications();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].level, NotificationLevel::Error);
    assert_eq!(
        notes[0].body,
        format!("squashed: error: cannot lock ref 'refs/heads/squashed': is at {moved} but expected {old}")
    );
    assert!(host.notifications_with_actions().iter().all(|n| n.actions.is_empty()), "nothing to restore");
    assert_eq!(git_calls(&host).iter().filter(|c| c[0] == "branch").count(), 0, "nothing re-created");
}

#[test]
fn a_branch_moved_while_confirming_is_kept() {
    let (host, git, mut plugin) = opened(sample());
    check(&mut plugin, &host, 1, false);
    check(&mut plugin, &host, 2, false);
    check(&mut plugin, &host, 0, true);
    host.answer_next_prompt(Some(&["ok"]));
    // Moves right before the question: the user confirms deleting the old tip.
    git.borrow_mut().advance_after = Some(("merge-base".into(), "alpha".into(), false));

    press(&mut plugin, &host, "delete");

    assert!(git.borrow().branches.iter().any(|b| b.name == "alpha" && b.sha == fake_sha("advanced")));
    let notes = host.notifications();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(
        notes[0].body,
        format!(
            "alpha: error: cannot lock ref 'refs/heads/alpha': is at {} but expected {ALPHA_SHA}",
            fake_sha("advanced")
        )
    );
}

#[test]
fn a_branch_checked_out_since_listing_is_kept_without_asking() {
    let (host, git, mut plugin) = opened(sample());
    check(&mut plugin, &host, 1, false);
    check(&mut plugin, &host, 2, false);
    check(&mut plugin, &host, 0, true);
    // No scripted answer: a confirmation would be declined, and reported as kept.
    git.borrow_mut().branches.iter_mut().find(|b| b.name == "alpha").unwrap().worktree = "/repo-new".into();

    press(&mut plugin, &host, "delete");

    assert!(git.borrow().branches.iter().any(|b| b.name == "alpha"));
    assert_eq!(
        host.notifications()[0].body,
        "alpha: error: cannot delete branch 'alpha' used by worktree at '/repo-new'"
    );
}

#[test]
fn a_branch_checked_out_while_confirming_is_not_force_deleted() {
    let (host, git, mut plugin) = opened(sample());
    check(&mut plugin, &host, 1, false);
    check(&mut plugin, &host, 2, false);
    check(&mut plugin, &host, 0, true);
    host.answer_next_prompt(Some(&["ok"]));
    git.borrow_mut().check_out_after = Some(("merge-base".into(), "alpha".into()));

    press(&mut plugin, &host, "delete");

    assert!(git.borrow().branches.iter().any(|b| b.name == "alpha"));
    assert!(deleting_calls(&host).iter().all(|c| c[0] != "update-ref"));
    assert_eq!(
        host.notifications()[0].body,
        "alpha: error: cannot delete branch 'alpha' used by worktree at '/repo-new'"
    );
}

#[test]
fn a_branch_is_kept_when_its_worktrees_cannot_be_listed() {
    let (host, git, mut plugin) = opened(sample());
    check(&mut plugin, &host, 1, false);
    check(&mut plugin, &host, 2, false);
    check(&mut plugin, &host, 0, true);
    git.borrow_mut().worktree_list_fails = true;

    press(&mut plugin, &host, "delete");

    assert!(git.borrow().branches.iter().any(|b| b.name == "alpha"));
    assert!(deleting_calls(&host).iter().all(|c| c[0] != "merge-base"), "not asked");
    assert_eq!(host.notifications()[0].body, "alpha: error: the branch 'alpha' is not fully merged");
}

/// git calls of the delete batch started after `before` runs (up to the reload).
fn batch_calls(host: &MockHost, before: usize) -> Vec<Vec<String>> {
    git_calls(host)[before..].iter().take_while(|c| c[0] != "version").cloned().collect()
}

#[test]
fn a_branch_no_longer_squash_merged_asks_before_forcing() {
    let mut git = sample();
    git.branches.retain(|b| b.name != "gone" && b.name != "zeta");
    git.branches.push(branch("squashed").squashed());
    let (host, git, mut plugin) = opened(git);
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false), row("squashed", true)]));
    // Since the list was loaded, the branch got a commit HEAD does not have.
    git.borrow_mut().branches.iter_mut().find(|b| b.name == "squashed").unwrap().squashed = false;
    let before = host.process_runs().len();
    // No scripted answer: the confirmation is declined.

    press(&mut plugin, &host, "delete");

    assert_eq!(
        batch_calls(&host, before),
        [pinned_start("squashed"), pinned_squash_check("squashed"), pinned_head_patch_ids("squashed"),].concat()
    );
    assert_eq!(host.notifications()[0].body, "Kept 1 branch not fully merged: squashed");
    assert!(git.borrow().branches.iter().any(|b| b.name == "squashed"));
}

#[test]
fn a_cancelled_prune_deletes_nothing() {
    let (host, git, mut plugin) = opened(FakeGit { prune_cancelled: true, ..with_stale_worktrees() });

    press(&mut plugin, &host, "delete");

    assert_eq!(deleting_calls(&host), calls(&[&["worktree", "prune"]]));
    let notes = host.notifications();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].body, "Cancelled; 4 branches not processed.");
    assert_eq!(git.borrow().branches.len(), 8);
}

fn with_stale_worktrees() -> FakeGit {
    let mut git = sample();
    git.branches.push(branch("stale").stale_worktree("/old-wt"));
    git.branches.push(branch("stale-too").stale_worktree("/old-wt2"));
    git
}

#[test]
fn missing_worktrees_are_pruned_once_before_deleting() {
    let (host, git, mut plugin) = opened(with_stale_worktrees());
    assert_eq!(
        rows(&mut plugin, &host),
        Ok(vec![row("alpha", false), row("gone", true), row("stale", true), row("stale-too", true), row("zeta", true)])
    );

    press(&mut plugin, &host, "delete");

    let calls = deleting_calls(&host);
    assert_eq!(calls[0], vec!["worktree", "prune"]);
    assert_eq!(calls.iter().filter(|c| c[0] == "worktree").count(), 1);
    assert_eq!(host.notifications()[0].body, "Deleted 4 branches: gone, stale, stale-too, zeta");
    assert!(git.borrow().branches.iter().all(|b| !b.name.starts_with("stale")));
}

#[test]
fn nothing_is_pruned_unless_a_selected_branch_needs_it() {
    let (host, _git, mut plugin) = opened(with_stale_worktrees());
    check(&mut plugin, &host, 2, false);
    check(&mut plugin, &host, 3, false);

    press(&mut plugin, &host, "delete");

    assert!(deleting_calls(&host).iter().all(|c| c[0] != "worktree"));
    assert_eq!(host.notifications()[0].body, "Deleted 2 branches: gone, zeta");
}

#[test]
fn a_failed_prune_is_reported_and_deleting_goes_on() {
    let (host, _git, mut plugin) =
        opened(FakeGit { prune_error: Some("fatal: cannot lock worktrees".into()), ..with_stale_worktrees() });

    press(&mut plugin, &host, "delete");

    assert_eq!(deleting_calls(&host)[0], vec!["worktree", "prune"]);
    let notes = host.notifications();
    assert_eq!(notes[0].body, "Deleted 2 branches: gone, zeta");
    assert_eq!(notes[1].level, NotificationLevel::Error);
    assert_eq!(
        notes[1].body,
        "git worktree prune: fatal: cannot lock worktrees\n\
         stale: error: cannot delete branch 'stale' used by worktree at '/old-wt'\n\
         stale-too: error: cannot delete branch 'stale-too' used by worktree at '/old-wt2'"
    );
}
