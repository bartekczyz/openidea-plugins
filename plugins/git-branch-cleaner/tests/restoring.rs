//! Restoring deleted branches from the notification's Restore action (MockHost).

mod common;

use common::*;
use git_branch_cleaner::{BranchCleaner, COMMAND_DELETE_OLD_BRANCHES, COMMAND_RESTORE_BRANCHES, VIEW};
use openidea_plugin::mock::{MockHost, Notification};
use openidea_plugin::views::{ViewEvent, Views};
use openidea_plugin::{Error, NotificationLevel, Plugin};

/// Opens the list, deletes the pre-checked branches and returns the Restore argument.
fn delete_defaults(host: &MockHost, plugin: &mut BranchCleaner) -> String {
    plugin.run_command(COMMAND_DELETE_OLD_BRANCHES, &host.invocation(), None).unwrap();
    plugin.handle(VIEW, ViewEvent::Button("delete".into()), &host.invocation()).unwrap();
    host.notifications_with_actions()[0].actions[0].argument.clone().unwrap()
}

fn restore(plugin: &mut BranchCleaner, host: &MockHost, arg: Option<&str>) -> Result<Option<String>, Error> {
    plugin.run_command(COMMAND_RESTORE_BRANCHES, &host.invocation(), arg)
}

#[test]
fn restore_recreates_the_deleted_branches_and_reloads() {
    let (host, git) = install(sample());
    let mut plugin = BranchCleaner::default();
    let arg = delete_defaults(&host, &mut plugin);
    let before = host.process_runs().len();
    let refreshes = host.refreshed_views().len();

    assert_eq!(restore(&mut plugin, &host, Some(&arg)), Ok(None));

    let calls: Vec<Vec<String>> = git_calls(&host)[before..].to_vec();
    assert_eq!(calls[0], vec!["branch".to_owned(), "gone".into(), fake_sha("gone")]);
    assert_eq!(calls[1], vec!["branch".to_owned(), "zeta".into(), fake_sha("zeta")]);
    assert_eq!(
        host.notifications().last(),
        Some(&Notification {
            level: NotificationLevel::Info,
            title: "Branches Restored".into(),
            body: "Restored 2 branches: gone, zeta".into(),
        })
    );
    assert!(git.borrow().branches.iter().any(|b| b.name == "gone" && b.sha == fake_sha("gone")));
    assert_eq!(host.tasks().iter().filter(|t| t.title == "Restoring branches...").count(), 1);
    assert_eq!(host.refreshed_views().len(), refreshes + 1);
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false), row("gone", true), row("zeta", true)]));
}

#[test]
fn restore_reports_branches_that_cannot_be_recreated() {
    let (host, git) = install(sample());
    let mut plugin = BranchCleaner::default();
    let arg = delete_defaults(&host, &mut plugin);
    git.borrow_mut().branches.push(branch("zeta"));

    restore(&mut plugin, &host, Some(&arg)).unwrap();

    let notes = host.notifications();
    assert_eq!(notes[notes.len() - 2].body, "Restored 1 branch: gone");
    assert_eq!(
        notes[notes.len() - 1],
        Notification {
            level: NotificationLevel::Error,
            title: "Branch Restore Failed".into(),
            body: "zeta: fatal: a branch named 'zeta' already exists".into(),
        }
    );
}

#[test]
fn a_cancelled_restore_still_reports_what_was_restored_and_reloads() {
    let (host, git) = install(sample());
    let mut plugin = BranchCleaner::default();
    let arg = delete_defaults(&host, &mut plugin);
    git.borrow_mut().restore_cancelled = Some("zeta".into());

    assert_eq!(restore(&mut plugin, &host, Some(&arg)), Err(Error::Cancelled));

    assert_eq!(host.notifications().last().map(|n| n.body.as_str()), Some("Restored 1 branch: gone"));
    assert_eq!(rows(&mut plugin, &host), Ok(vec![row("alpha", false), row("gone", true)]));
}

#[test]
fn restore_rejects_bad_arguments_without_running_git() {
    let (host, _git) = install(sample());
    let mut plugin = BranchCleaner::default();

    assert!(matches!(restore(&mut plugin, &host, None), Err(Error::Invalid(_))));
    let unsafe_name = format!(r#"{{"root":"/repo","branches":[["--upload-pack=x","{}"]]}}"#, fake_sha("x"));
    assert!(matches!(restore(&mut plugin, &host, Some(&unsafe_name)), Err(Error::Invalid(_))));
    assert!(host.process_runs().is_empty());
    assert_eq!(host.refreshed_views(), vec![VIEW, VIEW], "refreshed even on failure");
}
