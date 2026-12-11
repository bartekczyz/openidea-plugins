//! Git Branch Cleaner: deletes local branches whose upstream is missing or gone.
//! Host glue lives here and in `git`; `refs`, `model`, `report` and `ui` are pure.

pub mod git;
mod messages;
pub mod model;
pub mod refs;
pub mod report;
mod ui;

use crate::git::{Git, LoadError};
use crate::messages::*;
use crate::model::{
    Session, any_checked_stale_worktree, checked_names, decode_session, encode_session, parse_row_key,
    select_repository, set_checked, squashed_names, toggle_all,
};
use crate::report::{RestorePlan, Summary, decode_restore, encode_restore, run_batch, summarize, summarize_restore};
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{
    Error, Invocation, NotificationAction, NotificationLevel, Plugin, Project, host, register_plugin,
};

pub fn unused_probe() {}

pub const VIEW: &str = "branches";
pub const COMMAND_DELETE_OLD_BRANCHES: &str = "delete-old-branches";
pub const COMMAND_RESTORE_BRANCHES: &str = "restore-branches";
/// Storage key prefix of a project's list (followed by the project root): the list
/// outlives an idle instance.
const SESSION_KEY_PREFIX: &str = "session:";

#[derive(Default)]
pub struct BranchCleaner {
    /// The loaded list, mirrored in storage per project: the host reclaims an idle
    /// instance, and the next one reads it back (see [`Self::session`]).
    session: Option<Session>,
    /// Root of the project `session` belongs to.
    project: Option<String>,
}

impl Plugin for BranchCleaner {
    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        match id {
            COMMAND_DELETE_OLD_BRANCHES => self.open(ctx).map(|()| None),
            COMMAND_RESTORE_BRANCHES => self.restore(ctx, arg).map(|()| None),
            _ => Err(format!("unknown command {id}").into()),
        }
    }
}

impl Views for BranchCleaner {
    fn render(&mut self, view: &str, _viewport: Option<Viewport>, ctx: &Invocation) -> Result<View, Error> {
        if view != VIEW {
            return Err(Error::NotFound(view.into()));
        }
        Ok(ui::render(self.session(ctx).map(|s| &*s)))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        if view != VIEW {
            return Err(Error::NotFound(view.into()));
        }
        let result = match event {
            ViewEvent::Field(key, value) => {
                if let (Some(session), Some(index)) = (self.session(ctx), parse_row_key(&key)) {
                    set_checked(&mut session.rows, index, value == "true");
                    self.save();
                }
                Ok(())
            }
            ViewEvent::Button(id) if id == ui::BUTTON_TOGGLE_ALL => {
                if let Some(session) = self.session(ctx) {
                    toggle_all(&mut session.rows);
                    self.save();
                }
                Ok(())
            }
            ViewEvent::Button(id) if id == ui::BUTTON_REFRESH => self.refresh(ctx),
            ViewEvent::Button(id) if id == ui::BUTTON_DELETE => self.delete_selected(ctx),
            _ => Ok(()),
        };
        host::refresh_view(VIEW);
        result
    }
}

impl BranchCleaner {
    /// The list shown in `ctx`'s project; after an idle reclaim or in another project's
    /// window, read back from that project's storage (see [`stored_session`]). `None`
    /// while its repository is not one of the project's, however it was loaded.
    fn session(&mut self, ctx: &Invocation) -> Option<&mut Session> {
        let project = ctx.project()?;
        let project_root = project.root().ok();
        if self.session.is_none() || self.project != project_root {
            self.session = project_root.as_deref().and_then(stored_session);
            self.project = project_root;
        }
        let session = self.session.as_mut()?;
        is_project_repository(ctx, &project, &session.root).then_some(session)
    }

    /// Replaces the list shown in `project` and stores it.
    fn set_session(&mut self, project: &Project, session: Option<Session>) {
        self.session = session;
        self.project = project.root().ok();
        self.save();
    }

    /// Mirrors the shown list into its project's storage. Best effort: without storage
    /// the list only lives as long as this instance.
    fn save(&self) {
        let Some(project_root) = &self.project else { return };
        let key = session_key(project_root);
        let _ = match &self.session {
            Some(session) => host::storage::set(&key, &encode_session(session)),
            None => host::storage::delete(&key),
        };
    }

    /// "Delete Old Branches...": load the list of the repository in context and show it.
    /// Always refreshes the view, whatever happened (a failed load clears the list).
    fn open(&mut self, ctx: &Invocation) -> Result<(), Error> {
        let result = self.list_and_reveal(ctx);
        host::refresh_view(VIEW);
        result
    }

    fn list_and_reveal(&mut self, ctx: &Invocation) -> Result<(), Error> {
        let Some((project, root)) = resolve(ctx)? else { return report_no_repository() };
        self.load(&project, root)?;
        if self.session.is_some() {
            host::reveal_view(VIEW)?;
        }
        Ok(())
    }

    /// Reloads the shown repository, or the one in context when nothing is shown.
    fn refresh(&mut self, ctx: &Invocation) -> Result<(), Error> {
        let target = match self.session(ctx) {
            Some(session) => {
                let root = session.root.clone();
                Some((window_project(ctx)?, root))
            }
            None => resolve(ctx)?,
        };
        let Some((project, root)) = target else { return report_no_repository() };
        self.load(&project, root)
    }

    /// Loads the list in a task; on failure notifies and forgets the old list.
    fn load(&mut self, project: &Project, root: String) -> Result<(), Error> {
        let task = host::begin_task(LOADING_TASK, true);
        let result = git::load(&Git::new(project, &root), &task);
        drop(task);
        match result {
            Ok(rows) => {
                self.set_session(project, Some(Session { root, rows }));
                Ok(())
            }
            Err(e) => {
                self.set_session(project, None);
                report_load_error(e)
            }
        }
    }

    /// "Delete selected": deletes the checked branches, reports, reloads.
    fn delete_selected(&mut self, ctx: &Invocation) -> Result<(), Error> {
        let Some(session) = self.session(ctx) else { return Ok(()) };
        let names = checked_names(&session.rows);
        if names.is_empty() {
            return Ok(());
        }
        let squashed = squashed_names(&session.rows);
        let prune = any_checked_stale_worktree(&session.rows);
        let root = session.root.clone();
        let project = window_project(ctx)?;
        let git = Git::new(&project, &root);
        let task = host::begin_task(DELETING_TASK, true);
        // Once for the batch: `git branch -d` refuses a branch of a missing worktree.
        let pruned = if prune { git::prune_worktrees(&git) } else { Ok(None) };
        let total = names.len() as u32;
        let (outcomes, not_processed) = match pruned {
            Err(_) => (Vec::new(), names.len()), // cancelled
            Ok(_) => run_batch(
                &names,
                || task.is_cancelled(),
                |i, name| task.report(i as u32, Some(total), Some(name)),
                |name| git::delete_branch(&git, name, squashed.contains(name)),
            ),
        };
        drop(task);
        let mut summary = summarize(&outcomes, not_processed);
        if let Ok(Some(reason)) = pruned {
            summary.prepend_error(format!("git worktree prune: {reason}"));
        }
        let notified = notify_deleted(&summary, &root);
        self.reload_after_delete(&project, root, notified)
    }

    /// Reloads the list after a delete batch, even when reporting it failed.
    fn reload_after_delete(
        &mut self,
        project: &Project,
        root: String,
        notified: Result<(), Error>,
    ) -> Result<(), Error> {
        let reloaded = self.load(project, root);
        notified.and(reloaded)
    }

    /// The Restore action: re-creates deleted branches at their old tips.
    /// Always refreshes the view, whatever happened. A cancel stops the loop but still
    /// reports and reloads what was restored, then returns [`Error::Cancelled`].
    fn restore(&mut self, ctx: &Invocation, arg: Option<&str>) -> Result<(), Error> {
        let result = self.restore_branches(ctx, arg);
        host::refresh_view(VIEW);
        result
    }

    fn restore_branches(&mut self, ctx: &Invocation, arg: Option<&str>) -> Result<(), Error> {
        let plan = decode_restore(arg.unwrap_or_default()).map_err(Error::Invalid)?;
        let project = window_project(ctx)?;
        let git = Git::new(&project, &plan.root);
        let task = host::begin_task(RESTORING_TASK, false);
        let total = plan.branches.len() as u32;
        let (mut restored, mut failed, mut cancelled) = (Vec::new(), Vec::new(), false);
        for (i, (name, sha)) in plan.branches.iter().enumerate() {
            task.report(i as u32, Some(total), Some(name));
            match git.run(&["branch", name, sha]) {
                Ok(out) if refs::succeeded(&out) => restored.push(name.clone()),
                Ok(out) => failed.push((name.clone(), refs::failure_message(&out))),
                Err(Error::Cancelled) => {
                    cancelled = true;
                    break;
                }
                Err(e) => failed.push((name.clone(), e.to_string())),
            }
        }
        drop(task);
        let Summary { info, error, .. } = summarize_restore(&restored, &failed);
        if let Some(body) = info {
            host::notify(NotificationLevel::Info, RESTORED_TITLE, &body);
        }
        if let Some(body) = error {
            host::notify(NotificationLevel::Error, RESTORE_FAILED_TITLE, &body);
        }
        if self.session(ctx).is_some_and(|s| s.root == plan.root) {
            self.load(&project, plan.root)?;
        }
        if cancelled { Err(Error::Cancelled) } else { Ok(()) }
    }
}

fn session_key(project_root: &str) -> String {
    format!("{SESSION_KEY_PREFIX}{project_root}")
}

/// The list [`BranchCleaner::save`] kept for the project at `project_root`. An
/// unreadable one is deleted.
fn stored_session(project_root: &str) -> Option<Session> {
    let key = session_key(project_root);
    let text = host::storage::get(&key).ok()??;
    let session = decode_session(&text);
    if session.is_none() {
        let _ = host::storage::delete(&key);
    }
    session
}

/// Whether `root` is still one of the project's repositories (as [`resolve`] finds them).
fn is_project_repository(ctx: &Invocation, project: &Project, root: &str) -> bool {
    let root = root.to_owned();
    ctx.git_action_context().is_some_and(|g| g.repositories.contains(&root))
        || project.vcs_roots().is_ok_and(|roots| roots.contains(&root))
}

/// The window's project and the repository to clean, `None` when there is none.
fn resolve(ctx: &Invocation) -> Result<Option<(Project, String)>, Error> {
    let Some(project) = ctx.project() else { return Ok(None) };
    let roots = match ctx.git_action_context() {
        Some(git) if !git.repositories.is_empty() => git.repositories,
        _ => project.vcs_roots()?,
    };
    let context_path = ctx.selected_paths().into_iter().next().or_else(|| ctx.editor().map(|e| e.path()));
    let root = select_repository(&roots, context_path.as_deref(), &project.root()?);
    Ok(root.map(|root| (project, root)))
}

/// The project of the invoking window, required by actions on a known repository.
fn window_project(ctx: &Invocation) -> Result<Project, Error> {
    ctx.project().ok_or_else(|| Error::Invalid("no project in this window".into()))
}

/// Notifies that no repository is in context; not an error for the caller.
fn report_no_repository() -> Result<(), Error> {
    host::notify(NotificationLevel::Error, LIST_FAILED_TITLE, NO_REPOSITORY_BODY);
    Ok(())
}

/// Notifies about a load failure; host errors are returned instead.
fn report_load_error(e: LoadError) -> Result<(), Error> {
    let (title, body) = match e {
        LoadError::GitMissing(detail) => (GIT_MISSING_TITLE, format!("{GIT_MISSING_BODY}\n{detail}")),
        LoadError::GitUnsupported => (GIT_MISSING_TITLE, GIT_UNSUPPORTED_BODY.to_owned()),
        LoadError::Failed(message) => (LIST_FAILED_TITLE, message),
        LoadError::Host(e) => return Err(e),
    };
    host::notify(NotificationLevel::Error, title, &body);
    Ok(())
}

/// The batch's Info notification (with Restore when something was deleted) and Error one.
fn notify_deleted(summary: &Summary, root: &str) -> Result<(), Error> {
    if let Some(body) = &summary.info {
        let plan = RestorePlan { root: root.to_owned(), branches: summary.restore.clone() };
        match (!plan.branches.is_empty()).then(|| encode_restore(&plan)).flatten() {
            Some(arg) => host::notify_with_actions(
                NotificationLevel::Info,
                DELETED_TITLE,
                body,
                &[NotificationAction::new(RESTORE_ACTION, COMMAND_RESTORE_BRANCHES).argument(arg)],
            )?,
            None => host::notify(NotificationLevel::Info, DELETED_TITLE, body),
        }
    }
    if let Some(body) = &summary.error {
        host::notify(NotificationLevel::Error, DELETE_FAILED_TITLE, body);
    }
    Ok(())
}

register_plugin!(BranchCleaner, views);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::views::Body;

    #[test]
    fn the_view_starts_with_a_hint() {
        let host = MockHost::install();
        let view = BranchCleaner::default().render(VIEW, None, &host.invocation()).unwrap();
        assert_eq!(view.body, Body::Message(EMPTY_HINT.into()));
    }

    #[test]
    fn reloads_after_deleting_even_when_the_report_failed() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:git", "storage"]);
        host.set_project_root(Some("/repo"));
        host.on_process("git", |args, _| {
            let stdout = if args.last().is_some_and(|a| a == "version") { "git version 2.54.0\n" } else { "" };
            Ok(openidea_plugin::ProcessOutput { status: Some(0), stdout: stdout.into(), stderr: String::new() })
        });
        let project = host.invocation().project().unwrap();
        let mut plugin = BranchCleaner::default();
        let failed = Err(Error::Failed("notify".into()));

        assert_eq!(plugin.reload_after_delete(&project, "/repo".into(), failed.clone()), failed);
        assert!(plugin.session.is_some(), "the list was reloaded");
    }

    #[test]
    fn unknown_views_and_commands_fail() {
        let host = MockHost::install();
        let mut plugin = BranchCleaner::default();
        assert_eq!(plugin.render("other", None, &host.invocation()).unwrap_err(), Error::NotFound("other".into()));
        assert!(plugin.run_command("nope", &host.invocation(), None).is_err());
    }
}
