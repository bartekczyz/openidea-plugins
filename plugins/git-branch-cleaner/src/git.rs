//! Running git in the chosen repository (host glue).

use crate::messages::{FORCE_TITLE, force_body};
use crate::model::{BranchRow, build_rows};
use crate::refs::{self, failure_message, succeeded};
use crate::report::Outcome;
use openidea_plugin::host::{self, Command};
use openidea_plugin::{Error, ProcessOutput, Project, Task};
use std::collections::BTreeSet;

/// git in one repository; runs as `git -C <root> …` in the project.
pub struct Git<'a> {
    project: &'a Project,
    root: &'a str,
}

impl<'a> Git<'a> {
    pub(crate) fn new(project: &'a Project, root: &'a str) -> Self {
        Self { project, root }
    }

    /// Runs `git -C <root> <args>`. `Err` is a host error (not granted, cancelled…);
    /// a failing git is `Ok` with a non-zero status.
    pub fn run(&self, args: &[&str]) -> Result<ProcessOutput, Error> {
        self.run_with_input(args, None)
    }

    /// [`Self::run`] with `stdin` as the process's input.
    fn run_with_input(&self, args: &[&str], stdin: Option<&str>) -> Result<ProcessOutput, Error> {
        let cmd = Command::new("git").arg("-C").arg(self.root).args(args.iter().copied());
        host::run_command(&cmd, Some(self.project), stdin)
    }

    /// stdout of a successful run. `None` when git failed or the host refused or
    /// limited it (e.g. too much output); only a cancel is an error.
    fn output(&self, args: &[&str], stdin: Option<&str>) -> Result<Option<String>, Error> {
        match self.run_with_input(args, stdin) {
            Ok(out) if succeeded(&out) => Ok(Some(out.stdout)),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            _ => Ok(None),
        }
    }
}

/// Options of `git diff` / `git log -p` in the squash check: plain, complete output
/// whatever the user's config says, so patch ids of both sides are computed alike and
/// every change counts: binary files by their full blob ids (`--full-index`, which
/// `patch-id --verbatim` hashes, so their contents never count against the output
/// limit), and submodule changes even with `diff.ignoreSubmodules` (an empty diff
/// counts as merged).
pub const PLAIN_DIFF: [&str; 6] =
    ["--no-color", "--no-ext-diff", "--no-textconv", "--full-index", "--ignore-submodules=none", "--submodule=short"];

/// Options of `git log -p` in the squash check, after [`PLAIN_DIFF`]: whole commits
/// (`--full-diff`) that touch the path, every one even behind a merge whose first
/// parent has the same file (`--full-history`), and no `log.follow`, which fails with
/// `--full-diff`.
pub const LOG_OPTIONS: [&str; 4] = ["--no-follow", "--full-history", "--full-diff", "--format=commit%x20%H"];

/// `git patch-id` mode of the squash check: `--verbatim` keeps whitespace, so a branch
/// whose only difference is whitespace is not merged. git without it fails the check,
/// which then answers "not merged".
const PATCH_ID: [&str; 2] = ["patch-id", "--verbatim"];

/// Why the branch list could not be loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LoadError {
    /// git did not run; what went wrong.
    GitMissing(String),
    GitUnsupported,
    /// A git command failed or printed something unexpected.
    Failed(String),
    /// A host error to return as is (`Denied`, `Cancelled`).
    Host(Error),
}

impl From<Error> for LoadError {
    fn from(e: Error) -> Self {
        Self::Host(e)
    }
}

/// Checks git, lists the candidates and which of them are not merged into HEAD.
pub(crate) fn load(git: &Git, task: &Task) -> Result<Vec<BranchRow>, LoadError> {
    let version = match git.run(&["version"]) {
        Ok(out) if succeeded(&out) => out.stdout,
        Ok(out) => return Err(LoadError::GitMissing(failure_message(&out))),
        Err(e @ (Error::Denied(_) | Error::Cancelled)) => return Err(LoadError::Host(e)),
        Err(e) => return Err(LoadError::GitMissing(e.to_string())),
    };
    if !refs::parse_git_version(&version).is_some_and(refs::is_supported) {
        return Err(LoadError::GitUnsupported);
    }
    step(task, 1)?;
    let listing = git.run(&["for-each-ref", refs::BRANCH_FORMAT, "refs/heads"])?;
    if !succeeded(&listing) {
        return Err(LoadError::Failed(failure_message(&listing)));
    }
    let branches = refs::parse_branches(&listing.stdout).map_err(LoadError::Failed)?;
    let prunable = prunable_worktrees(git, &branches)?;
    let names = refs::candidate_names(&branches, &prunable);
    let stale = branches.iter().filter(|b| b.has_stale_worktree(&prunable)).map(|b| b.name.clone()).collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    step(task, 2)?;
    let unmerged = git.run(&["for-each-ref", "--no-merged=HEAD", refs::REFNAME_FORMAT, "refs/heads"])?;
    if !succeeded(&unmerged) {
        return Err(LoadError::Failed(failure_message(&unmerged)));
    }
    let unmerged = refs::parse_ref_names(&unmerged.stdout).map_err(LoadError::Failed)?;
    let suspects: Vec<&String> = names.iter().filter(|n| unmerged.contains(*n)).collect();
    let mut squashed = BTreeSet::new();
    for (i, name) in suspects.iter().enumerate() {
        if task.is_cancelled() {
            return Err(LoadError::Host(Error::Cancelled));
        }
        task.report(i as u32, Some(suspects.len() as u32), Some(name));
        // Unpinned refs: the result only preselects the row; deleting proves it again.
        if is_squash_merged(git, "HEAD", &format!("refs/heads/{name}"))? {
            squashed.insert((*name).clone());
        }
    }
    Ok(build_rows(names, &unmerged, &squashed, &stale))
}

/// Paths of the worktrees whose folder is gone, when a branch is checked out in a
/// worktree other than this one. Empty when git cannot tell (those stay hidden).
fn prunable_worktrees(git: &Git, branches: &[refs::LocalBranch]) -> Result<BTreeSet<String>, Error> {
    if !branches.iter().any(|b| !b.is_head && !b.worktree.is_empty()) {
        return Ok(BTreeSet::new());
    }
    let list = git.output(&["worktree", "list", "--porcelain"], None)?;
    Ok(list.as_deref().map(refs::parse_prunable_worktrees).unwrap_or_default())
}

/// `git worktree prune`: forgets worktrees whose folder is gone, so their branches can
/// be deleted. `Ok(Some(_))` is a failure to tell the user; `Err` only a cancel.
pub(crate) fn prune_worktrees(git: &Git) -> Result<Option<String>, Error> {
    match git.run(&["worktree", "prune"]) {
        Ok(out) if succeeded(&out) => Ok(None),
        Ok(out) => Ok(Some(failure_message(&out))),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        Err(e) => Ok(Some(e.to_string())),
    }
}

fn step(task: &Task, done: u32) -> Result<(), LoadError> {
    if task.is_cancelled() {
        return Err(LoadError::Host(Error::Cancelled));
    }
    task.report(done, Some(3), None);
    Ok(())
}

/// Whether the changes of `tip`, which `head` does not reach, are on `head` anyway: its
/// diff from the merge base has the patch id of a `head` commit since that base (a
/// squash merge), or is empty. Pass object ids for an answer about those commits only.
/// Read-only; any failure answers `false` (the branch stays unchecked and deleting it
/// asks first).
fn is_squash_merged(git: &Git, head: &str, tip: &str) -> Result<bool, Error> {
    let Some(base) = git.output(&["merge-base", head, tip], None)? else { return Ok(false) };
    let base = base.trim().to_owned();
    if !refs::is_object_id(&base) {
        return Ok(false);
    }
    let diff_args = [&["diff"][..], &PLAIN_DIFF, &[&base, tip]].concat();
    let Some(diff) = git.output(&diff_args, None)? else { return Ok(false) };
    if diff.is_empty() {
        return Ok(true);
    }
    let Some(id) = git.output(&PATCH_ID, Some(&diff))?.as_deref().and_then(refs::parse_patch_id) else {
        return Ok(false);
    };
    Ok(head_patch_ids(git, &base, head, tip)?.is_some_and(|ids| ids.contains(&id)))
}

/// Patch ids of `head`'s commits since `base` that touch a path `tip` changes (whole
/// commits: `--full-diff`). One path is enough: a commit with the same patch id changes
/// the same files, so it touches every one of them; and the rest of the log can be far
/// over the output limit, as all paths can be over the host's limit of arguments.
/// `None` when git fails.
fn head_patch_ids(git: &Git, base: &str, head: &str, tip: &str) -> Result<Option<BTreeSet<String>>, Error> {
    let names_args = ["diff", "--name-only", "-z", "--no-renames", "--ignore-submodules=none", base, tip];
    let Some(names) = git.output(&names_args, None)? else { return Ok(None) };
    let pathspec = refs::first_literal_pathspec(&names);
    let range = format!("{base}..{head}");
    let mut log_args = [&["log", "-p"][..], &PLAIN_DIFF, &LOG_OPTIONS, &[&range]].concat();
    if let Some(pathspec) = &pathspec {
        log_args.extend(["--", pathspec.as_str()]);
    }
    let Some(log) = git.output(&log_args, None)? else { return Ok(None) };
    let ids = git.output(&PATCH_ID, Some(&log))?;
    Ok(ids.as_deref().map(refs::parse_patch_ids))
}

/// The object id `rev` names now, `None` when it names none.
fn object_id(git: &Git, rev: &str) -> Result<Option<String>, Error> {
    let out = git.run(&["rev-parse", "--verify", "--quiet", rev])?;
    Ok(succeeded(&out).then(|| out.stdout.trim().to_owned()))
}

/// Deletes one branch at the tip read first: `git branch -d`; when git refuses a branch
/// HEAD does not reach, one listed as `squashed` (see [`crate::model::Merged::Squashed`])
/// that the squash check, run again now on that tip, still finds merged is
/// force-deleted right away; any other one only when the user confirms. A branch git
/// considers in use (checked out, rebased or bisected in any worktree) is never
/// deleted, and a force delete removes the branch only while it is at that tip.
pub(crate) fn delete_branch(git: &Git, name: &str, squashed: bool) -> Result<Outcome, Error> {
    let failed = |reason: String| Outcome::Failed { name: name.to_owned(), reason };
    let Some(sha) = object_id(git, &format!("refs/heads/{name}"))? else {
        return Ok(failed("branch not found".to_owned()));
    };
    let refusal = match safe_delete(git, name, &sha)? {
        Safe::Deleted(outcome) => return Ok(outcome),
        Safe::InUse(reason) => return Ok(failed(reason)),
        Safe::Refused(reason) => reason,
    };
    // Exit status 1: not an ancestor of HEAD, so `-d` refused it as not fully merged;
    // any other refusal is final.
    let ancestor = git.run(&["merge-base", "--is-ancestor", &sha, "HEAD"])?;
    if ancestor.status != Some(1) {
        return Ok(failed(refusal));
    }
    // The list may be old (it outlives the instance): trust only a fresh check, of
    // pinned commits so the proof cannot be about other ones than those deleted.
    if squashed
        && let Some(head) = object_id(git, "HEAD")?
        && is_squash_merged(git, &head, &sha)?
    {
        // Merged by a squash merge: `-d` cannot see that, but nothing is lost.
        return force_delete(git, name, &sha, false);
    }
    if !host::confirm(FORCE_TITLE, &force_body(name))? {
        return Ok(Outcome::Skipped { name: name.to_owned() });
    }
    force_delete(git, name, &sha, true)
}

/// What `git branch -d` did with a branch.
enum Safe {
    Deleted(Outcome),
    /// Refused: checked out, rebased or bisected in a worktree (git names it).
    InUse(String),
    /// Refused for another reason, most likely as not fully merged.
    Refused(String),
}

/// `git branch -d`, with git's own checks: deletes a branch HEAD reaches unless it is in
/// use. Reports the tip it printed (in full: as long as `sha`), newer than `sha` if the
/// branch moved meanwhile, and reachable from HEAD either way; a symbolic branch prints
/// its target instead, and counts as deleted at `sha`, the commit it pointed at.
fn safe_delete(git: &Git, name: &str, sha: &str) -> Result<Safe, Error> {
    let out = git.run(&["-c", &format!("core.abbrev={}", sha.len()), "branch", "-d", name])?;
    if succeeded(&out) {
        let sha = refs::parse_deleted_tip(&out.stdout).unwrap_or_else(|| sha.to_owned());
        return Ok(Safe::Deleted(Outcome::Deleted { name: name.to_owned(), sha, forced: false }));
    }
    let reason = failure_message(&out);
    // Kept as in use, too, when the worktrees cannot be listed.
    let worktrees = git.output(&["worktree", "list", "--porcelain", "-z"], None)?;
    let in_use = worktrees.is_none_or(|list| refs::names_a_worktree(&out.stderr, &list));
    Ok(if in_use { Safe::InUse(reason) } else { Safe::Refused(reason) })
}

/// Deletes the branch only if it still points at `sha`, the tip proven merged or
/// confirmed: `git update-ref -d` with that old value, which git checks under the ref's
/// lock, so a branch that moved is kept. Right before, `git branch -d` runs git's own
/// checks again: in use now (kept), or merged since (deleted by it).
fn force_delete(git: &Git, name: &str, sha: &str, forced: bool) -> Result<Outcome, Error> {
    let failed = |reason: String| Ok(Outcome::Failed { name: name.to_owned(), reason });
    match safe_delete(git, name, sha)? {
        Safe::Deleted(outcome) => return Ok(outcome),
        Safe::InUse(reason) => return failed(reason),
        Safe::Refused(_) => {}
    }
    let out = git.run(&["update-ref", "--no-deref", "-d", &format!("refs/heads/{name}"), sha])?;
    if !succeeded(&out) {
        return failed(failure_message(&out));
    }
    // Its settings, as `git branch -D` removes them; most branches have none. Ignored
    // even when cancelled: the branch is deleted, and Restore must offer it.
    let _ = git.run(&["config", "--remove-section", &format!("branch.{name}")]);
    Ok(Outcome::Deleted { name: name.to_owned(), sha: sha.to_owned(), forced })
}
