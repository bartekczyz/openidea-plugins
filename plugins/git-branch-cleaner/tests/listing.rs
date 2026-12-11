//! Listing branches: the command, the view and its selection (MockHost).

mod common;

use common::*;
use git_branch_cleaner::{BranchCleaner, COMMAND_DELETE_OLD_BRANCHES, VIEW};
use openidea_plugin::mock::{MockHost, Notification};
use openidea_plugin::views::{Button, ViewEvent, Views};
use openidea_plugin::{Error, GitActionContext, NotificationLevel, Plugin, RepositoryInfo};

fn open(plugin: &mut BranchCleaner, host: &MockHost) -> Result<Option<String>, Error> {
    plugin.run_command(COMMAND_DELETE_OLD_BRANCHES, &host.invocation(), None)
}

fn error(title: &str, body: &str) -> Notification {
    Notification { level: NotificationLevel::Error, title: title.into(), body: body.into() }
}

#[test]
fn lists_candidates_sorted_with_merged_ones_checked() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();

    assert_eq!(open(&mut plugin, &host), Ok(None));

    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false), row("gone", true), row("zeta", true)]));
    assert_eq!(host.revealed_views(), vec![VIEW]);
    assert_eq!(host.refreshed_views(), vec![VIEW]);
    assert_eq!(host.tasks()[0].title, "Loading branch info...");
    assert!(host.tasks()[0].ended);
    assert!(host.notifications().is_empty());
    let calls = git_calls(&host);
    assert_eq!(calls[0], vec!["version"]);
    assert_eq!(
        calls[1],
        vec![
            "for-each-ref",
            "--format=%(refname)%09%(HEAD)%09%(upstream)%09%(upstream:track)%09%(worktreepath)",
            "refs/heads"
        ]
    );
    assert_eq!(calls[2], vec!["worktree", "list", "--porcelain"], "in-worktree is checked out elsewhere");
    assert_eq!(calls[3], vec!["for-each-ref", "--no-merged=HEAD", "--format=%(refname)", "refs/heads"]);
    assert_eq!(
        calls[4..],
        [squash_check("alpha"), head_patch_ids("alpha")].concat()[..],
        "only unmerged ones are checked"
    );
    assert!(host.process_runs().iter().all(|r| r.program == "git" && r.cwd.as_deref() == Some(ROOT)));
}

#[test]
fn view_status_and_toolbar_reflect_the_selection() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    let view = plugin.render(VIEW, None, &host.invocation()).unwrap();
    assert_eq!(view.status.as_deref(), Some("2 of 3 selected · /repo"));
    assert_eq!(view.toolbar[1], Button::new("toggle-all", "Select all"));
    assert_eq!(view.toolbar[2], Button::new("delete", "Delete selected"));
}

#[test]
fn no_candidates_shows_a_message_and_skips_the_merge_check() {
    let (host, _git) = install(FakeGit {
        branches: vec![branch("main").head(), branch("tracked").upstream("refs/remotes/origin/tracked", "")],
        ..FakeGit::default()
    });
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(rows(&mut plugin, &host), Err("No local branches without a tracked branch.".into()));
    assert_eq!(host.revealed_views(), vec![VIEW]);
    assert_eq!(git_calls(&host).len(), 2);
}

#[test]
fn checkbox_and_select_all_events_update_the_rows() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();
    let ctx = host.invocation();

    plugin.handle(VIEW, ViewEvent::Field("row:0".into(), "true".into()), &ctx).unwrap();
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", true), row("gone", true), row("zeta", true)]));
    let view = plugin.render(VIEW, None, &ctx).unwrap();
    assert_eq!(view.toolbar[1], Button::new("toggle-all", "Select none"));

    plugin.handle(VIEW, ViewEvent::Button("toggle-all".into()), &ctx).unwrap();
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false), row("gone", false), row("zeta", false)]));
    let view = plugin.render(VIEW, None, &ctx).unwrap();
    assert_eq!(view.toolbar[2], Button::new("delete", "Delete selected").enabled(false));

    plugin.handle(VIEW, ViewEvent::Button("toggle-all".into()), &ctx).unwrap();
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", true), row("gone", true), row("zeta", true)]));

    plugin.handle(VIEW, ViewEvent::Field("row:9".into(), "true".into()), &ctx).unwrap();
    plugin.handle(VIEW, ViewEvent::Field("header".into(), "x".into()), &ctx).unwrap();
    assert_eq!(host.refreshed_views().len(), 6, "open + one per event");
}

#[test]
fn refresh_reloads_the_shown_repository() {
    let (host, git) = install(sample());
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    git.borrow_mut().branches.push(branch("beta"));
    plugin.handle(VIEW, ViewEvent::Button("refresh".into()), &host.invocation()).unwrap();

    assert_eq!(
        rows(&mut plugin, &host),
        Ok(vec![row("alpha", false), row("beta", true), row("gone", true), row("zeta", true)])
    );
}

#[test]
fn shows_a_hint_before_anything_is_loaded() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();
    assert_eq!(
        rows(&mut plugin, &host),
        Err("Run \"Delete Old Branches...\" from the Git branches popup or the Tools menu to list branches.".into())
    );
    assert!(host.process_runs().is_empty());
}

#[test]
fn missing_git_is_reported() {
    let host = MockHost::install().with_capabilities(&["project.read", "vcs.read", "process:git", "storage"]);
    host.set_project_root(Some(ROOT));
    host.set_vcs_repositories(vec![RepositoryInfo { root: ROOT.into(), ..Default::default() }]);
    host.on_process("git", |_, _| Err(Error::Failed("No such file or directory".into())));
    let mut plugin = BranchCleaner::default();

    assert_eq!(open(&mut plugin, &host), Ok(None));

    assert_eq!(
        host.notifications(),
        vec![error("Cannot Find Git", "Cannot find git executable.\nNo such file or directory")]
    );
    assert!(host.revealed_views().is_empty());
}

#[test]
fn old_git_is_not_supported() {
    let (host, _git) = install(FakeGit { version: "git version 2.22.5\n".into(), ..sample() });
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(
        host.notifications(),
        vec![error("Cannot Find Git", "Your version of git is not supported. Git 2.23 or newer is required.")]
    );
    assert_eq!(git_calls(&host).len(), 1);
}

#[test]
fn no_repository_is_reported_without_running_git() {
    let (host, _git) = install(sample());
    host.set_vcs_repositories(vec![]);
    let mut plugin = BranchCleaner::default();

    assert_eq!(open(&mut plugin, &host), Ok(None));

    assert_eq!(host.notifications(), vec![error("Cannot List Branches", "Can't find git repository")]);
    assert!(host.process_runs().is_empty());
    assert!(host.revealed_views().is_empty());
}

#[test]
fn a_failing_merge_check_fails_closed() {
    let (host, _git) =
        install(FakeGit { unmerged_error: Some("fatal: malformed object name HEAD".into()), ..sample() });
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(host.notifications(), vec![error("Cannot List Branches", "fatal: malformed object name HEAD")]);
    assert!(host.revealed_views().is_empty());
    assert!(rows(&mut plugin, &host).is_err(), "nothing listed, nothing pre-checked");
}

#[test]
fn a_denied_git_grant_is_returned() {
    let (host, _git) = install(sample());
    let host = host.with_capabilities(&["project.read", "vcs.read", "storage"]);
    let mut plugin = BranchCleaner::default();

    assert_eq!(open(&mut plugin, &host), Err(Error::Denied("process:git".into())));
    assert!(host.notifications().is_empty());
}

#[test]
fn the_git_menu_chooses_among_several_repositories() {
    let (host, _git) = install(sample());
    let host = host.with_git_action_context(GitActionContext { repositories: vec![ROOT.into()], branch: None });
    host.set_project_root(Some("/"));
    host.set_vcs_repositories(vec![
        RepositoryInfo { root: ROOT.into(), ..Default::default() },
        RepositoryInfo { root: "/other".into(), ..Default::default() },
    ]);
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(rows(&mut plugin, &host).unwrap().len(), 3);
}

#[test]
fn refresh_without_a_list_loads_the_repository_in_context() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();

    plugin.handle(VIEW, ViewEvent::Button("refresh".into()), &host.invocation()).unwrap();

    assert_eq!(rows(&mut plugin, &host).unwrap().len(), 3);
    assert!(host.revealed_views().is_empty(), "the view is already showing");
}

#[test]
fn no_repository_still_refreshes_the_view() {
    let (host, _git) = install(sample());
    host.set_vcs_repositories(vec![]);
    let mut plugin = BranchCleaner::default();

    open(&mut plugin, &host).unwrap();

    assert_eq!(host.refreshed_views(), vec![VIEW]);
}

#[test]
fn a_host_error_clears_the_shown_list_and_refreshes_the_view() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();
    let host = host.with_capabilities(&["project.read", "vcs.read", "storage"]);

    assert_eq!(open(&mut plugin, &host), Err(Error::Denied("process:git".into())));

    assert_eq!(host.refreshed_views(), vec![VIEW, VIEW]);
    assert!(rows(&mut plugin, &host).is_err(), "the stale list is gone");
}

#[test]
fn the_list_survives_an_idle_reclaim() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();
    plugin.handle(VIEW, ViewEvent::Field("row:0".into(), "true".into()), &host.invocation()).unwrap();
    plugin.handle(VIEW, ViewEvent::Field("row:2".into(), "false".into()), &host.invocation()).unwrap();
    let runs = host.process_runs().len();

    // The host reclaimed the idle instance; the next render gets a fresh one.
    let mut fresh = BranchCleaner::default();

    assert_eq!(rows(&mut fresh, &host), Ok(vec![row("alpha", true), row("gone", true), row("zeta", false)]));
    let view = fresh.render(VIEW, None, &host.invocation()).unwrap();
    assert_eq!(view.status.as_deref(), Some("2 of 3 selected · /repo"));
    assert_eq!(host.process_runs().len(), runs, "restoring runs no git");
}

#[test]
fn a_reclaimed_instance_acts_on_the_restored_list() {
    let (host, _git) = install(sample());
    open(&mut BranchCleaner::default(), &host).unwrap();

    let mut fresh = BranchCleaner::default();
    fresh.handle(VIEW, ViewEvent::Button("toggle-all".into()), &host.invocation()).unwrap();

    assert_eq!(
        rows(&mut BranchCleaner::default(), &host),
        Ok(vec![row("alpha", true), row("gone", true), row("zeta", true)])
    );
}

#[test]
fn a_failed_load_forgets_the_stored_list() {
    let (host, git) = install(sample());
    open(&mut BranchCleaner::default(), &host).unwrap();
    assert!(host.storage().contains_key("session:/repo"));

    git.borrow_mut().unmerged_error = Some("fatal: boom".into());
    open(&mut BranchCleaner::default(), &host).unwrap();

    assert!(!host.storage().contains_key("session:/repo"));
    assert!(rows(&mut BranchCleaner::default(), &host).is_err());
}

#[test]
fn an_unreadable_stored_list_shows_the_hint_and_is_dropped() {
    let (host, _git) = install(sample());
    openidea_plugin::host::storage::set("session:/repo", "{not json").unwrap();

    assert_eq!(
        rows(&mut BranchCleaner::default(), &host),
        Err("Run \"Delete Old Branches...\" from the Git branches popup or the Tools menu to list branches.".into())
    );
    assert!(!host.storage().contains_key("session:/repo"));
}

#[test]
fn without_storage_the_list_still_works_in_memory() {
    let (host, _git) = install(sample());
    let host = host.with_capabilities(&["project.read", "vcs.read", "process:git"]);
    let mut plugin = BranchCleaner::default();

    assert_eq!(open(&mut plugin, &host), Ok(None));
    plugin.handle(VIEW, ViewEvent::Field("row:0".into(), "true".into()), &host.invocation()).unwrap();

    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", true), row("gone", true), row("zeta", true)]));
}

#[test]
fn squash_merged_branches_are_checked() {
    let mut git = sample();
    git.branches.push(branch("squashed").squashed());
    git.branches.push(branch("squashed-too").squashed());
    git.branches.push(branch("no-change").empty_diff());
    let (host, _git) = install(git);
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(
        rows(&mut plugin, &host),
        Ok(vec![
            row("alpha", false),
            row("gone", true),
            row("no-change", true),
            row("squashed", true),
            row("squashed-too", true),
            row("zeta", true),
        ])
    );
    assert_eq!(
        git_calls(&host)[4..],
        [
            squash_check("alpha"),
            head_patch_ids("alpha"),
            squash_check("no-change")[..2].to_vec(),
            squash_check("squashed"),
            head_patch_ids("squashed"),
            squash_check("squashed-too"),
            head_patch_ids("squashed-too"),
        ]
        .concat()[..],
        "an empty diff needs no patch id"
    );
    assert!(host.notifications().is_empty());
    let task = &host.tasks()[0];
    assert!(task.reports.contains(&(1, Some(4), Some("no-change".into()))), "{:?}", task.reports);
}

#[test]
fn a_squash_merged_branch_of_many_files_is_checked() {
    // More paths than the host passes arguments to one command (256).
    let mut git = sample();
    git.branches.push(FakeBranch { more_files: 300, ..branch("many").squashed() });
    let (host, _git) = install(git);
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert!(rows(&mut plugin, &host).unwrap().contains(&row("many", true)));
    assert!(git_calls(&host).contains(&head_patch_ids("many")[1]), "HEAD's log is limited to one path");
}

#[test]
fn a_failing_squash_check_leaves_the_branch_unchecked() {
    let mut git = sample();
    git.branches.push(branch("squashed").squashed());
    git.diff_error = Some("squashed".into());
    let (host, _git) = install(git);
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(
        rows(&mut plugin, &host),
        Ok(vec![row("alpha", false), row("gone", true), row("squashed", false), row("zeta", true)])
    );
    assert!(host.notifications().is_empty(), "not a load failure");
}

#[test]
fn a_squash_check_host_error_leaves_the_branch_unchecked() {
    let mut git = sample();
    git.branches.push(branch("squashed").squashed());
    let (host, git) = install(git);
    host.on_process("git", move |args, stdin| {
        if args.iter().any(|a| a == "log") {
            return Err(Error::Failed("output exceeds 4 MiB".into()));
        }
        git.borrow_mut().run(args, stdin)
    });
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(
        rows(&mut plugin, &host),
        Ok(vec![row("alpha", false), row("gone", true), row("squashed", false), row("zeta", true)])
    );
}

#[test]
fn branches_of_missing_worktrees_are_listed() {
    let mut git = sample();
    git.branches.push(branch("stale").upstream("refs/remotes/origin/stale", "[gone]").stale_worktree("/old-wt"));
    let (host, _git) = install(git);
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(
        rows(&mut plugin, &host),
        Ok(vec![row("alpha", false), row("gone", true), row("stale", true), row("zeta", true)]),
        "in-worktree, whose folder exists, stays hidden"
    );
    assert_eq!(git_calls(&host)[2], vec!["worktree", "list", "--porcelain"]);
}

#[test]
fn without_a_worktree_list_branches_of_missing_worktrees_stay_hidden() {
    let mut git = sample();
    git.branches.push(branch("stale").stale_worktree("/old-wt"));
    git.worktree_list_fails = true;
    let (host, _git) = install(git);
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();

    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false), row("gone", true), row("zeta", true)]));
    assert!(host.notifications().is_empty());
}

#[test]
fn the_worktree_list_is_skipped_without_other_worktrees() {
    let mut git = sample();
    git.branches.retain(|b| b.name != "in-worktree");
    let (host, _git) = install(git);
    open(&mut BranchCleaner::default(), &host).unwrap();

    assert!(git_calls(&host).iter().all(|c| c[0] != "worktree"));
}

#[test]
fn a_list_of_another_project_is_not_shown() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();
    let runs = host.process_runs().len();

    // The same plugin, rendered in a window of another project.
    host.set_project_root(Some("/other"));
    host.set_vcs_repositories(vec![RepositoryInfo { root: "/other".into(), ..Default::default() }]);
    let hint =
        Err("Run \"Delete Old Branches...\" from the Git branches popup or the Tools menu to list branches.".into());

    assert_eq!(rows(&mut BranchCleaner::default(), &host), hint, "after a reclaim");
    assert_eq!(rows(&mut plugin, &host), hint, "in the same instance");
    assert_eq!(host.process_runs().len(), runs, "no git runs");
    assert!(host.storage().contains_key("session:/repo"), "project /repo keeps its list");
}

#[test]
fn a_stored_list_of_a_repository_the_project_no_longer_has_is_not_shown() {
    let (host, _git) = install(sample());
    open(&mut BranchCleaner::default(), &host).unwrap();

    host.set_vcs_repositories(vec![RepositoryInfo { root: "/repo/other".into(), ..Default::default() }]);

    assert!(rows(&mut BranchCleaner::default(), &host).is_err());
}

#[test]
fn a_loaded_list_of_a_repository_the_project_no_longer_has_is_not_acted_on() {
    let (host, git) = install(sample());
    let mut plugin = BranchCleaner::default();
    open(&mut plugin, &host).unwrap();
    let runs = host.process_runs().len();

    host.set_vcs_repositories(vec![RepositoryInfo { root: "/repo/other".into(), ..Default::default() }]);
    plugin.handle(VIEW, ViewEvent::Button("delete".into()), &host.invocation()).unwrap();

    assert_eq!(host.process_runs().len(), runs, "no git runs");
    assert_eq!(git.borrow().branches.len(), 6, "nothing deleted");
    assert!(rows(&mut plugin, &host).is_err(), "the same instance shows no list");
}
