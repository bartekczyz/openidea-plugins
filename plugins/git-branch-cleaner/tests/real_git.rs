//! Checks the git formats and parsing against the real git on this machine, in a
//! throw-away repository. Skipped when git is not installed.

use git_branch_cleaner::git::{LOG_OPTIONS, PLAIN_DIFF};
use git_branch_cleaner::refs::{
    BRANCH_FORMAT, REFNAME_FORMAT, candidate_names, first_literal_pathspec, names_a_worktree, parse_branches,
    parse_deleted_tip, parse_patch_id, parse_patch_ids, parse_prunable_worktrees, parse_ref_names,
};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Repository-locating variables (`git rev-parse --local-env-vars`) that git sets for
/// hooks and `rebase --exec`; inherited, they would point the commands at the outer repo.
const REPO_ENV: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// Runs git in `dir`, isolated from the user's and the system's git config and from
/// any repository inherited through the environment.
fn git(dir: &Path, args: &[&str]) -> Output {
    command(dir, args).output().expect("git runs")
}

/// [`git`] with `stdin` as input.
fn git_input(dir: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = command(dir, args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("git runs");
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    for var in REPO_ENV {
        command.env_remove(var);
    }
    command
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
        .args(args);
    command
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = git(dir, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn stdout(out: Output) -> String {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn git_missing() -> bool {
    let missing = Command::new("git").arg("--version").output().is_err();
    if missing {
        eprintln!("git is not installed; skipped");
    }
    missing
}

/// A fresh directory with an empty `repo` folder; unique across the tests running at once.
fn scratch() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("gbc-{}-{nanos}-{n}", std::process::id()));
    std::fs::create_dir_all(dir.join("repo")).unwrap();
    dir
}

#[test]
fn formats_and_parsing_match_real_git() {
    if git_missing() {
        return;
    }
    let base = scratch();
    let repo = base.join("repo");
    ok(&repo, &["init", "-q", "-b", "main"]);
    ok(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    ok(&repo, &["remote", "add", "origin", "https://example.invalid/repo.git"]);
    for name in ["local", "gone", "live", "in-worktree", "unmerged"] {
        ok(&repo, &["branch", name]);
    }
    // `gone` tracks a remote branch that no longer exists; `live` one that does.
    ok(&repo, &["config", "branch.gone.remote", "origin"]);
    ok(&repo, &["config", "branch.gone.merge", "refs/heads/gone"]);
    ok(&repo, &["update-ref", "refs/remotes/origin/live", "HEAD"]);
    ok(&repo, &["config", "branch.live.remote", "origin"]);
    ok(&repo, &["config", "branch.live.merge", "refs/heads/live"]);
    ok(&repo, &["worktree", "add", "-q", base.join("wt").to_str().unwrap(), "in-worktree"]);
    ok(&repo, &["checkout", "-q", "unmerged"]);
    ok(&repo, &["commit", "-q", "--allow-empty", "-m", "only on unmerged"]);
    ok(&repo, &["checkout", "-q", "main"]);

    let listing = ok(&repo, &["for-each-ref", BRANCH_FORMAT, "refs/heads"]);
    let branches = parse_branches(&listing).unwrap();
    let main = branches.iter().find(|b| b.name == "main").unwrap();
    assert!(main.is_head && !main.worktree.is_empty(), "{main:?}");
    let gone = branches.iter().find(|b| b.name == "gone").unwrap();
    assert_eq!((gone.upstream.as_str(), gone.track.as_str()), ("refs/remotes/origin/gone", "[gone]"));
    let live = branches.iter().find(|b| b.name == "live").unwrap();
    assert_eq!((live.upstream.as_str(), live.track.as_str()), ("refs/remotes/origin/live", ""));
    assert_eq!(candidate_names(&branches, &BTreeSet::new()), vec!["gone", "local", "unmerged"]);

    let unmerged = parse_ref_names(&ok(&repo, &["for-each-ref", "--no-merged=HEAD", REFNAME_FORMAT, "refs/heads"]));
    assert_eq!(unmerged.unwrap().into_iter().collect::<Vec<_>>(), vec!["unmerged"]);

    // What the delete flow relies on: `-d` refuses an unmerged branch with status 1,
    // and `merge-base --is-ancestor` tells that case apart with status 1.
    assert_eq!(git(&repo, &["branch", "-d", "unmerged"]).status.code(), Some(1));
    assert_eq!(git(&repo, &["merge-base", "--is-ancestor", "refs/heads/unmerged", "HEAD"]).status.code(), Some(1));
    assert_eq!(git(&repo, &["merge-base", "--is-ancestor", "refs/heads/local", "HEAD"]).status.code(), Some(0));
    assert_eq!(git(&repo, &["branch", "-d", "in-worktree"]).status.code(), Some(1), "checked out elsewhere");

    std::fs::remove_dir_all(&base).ok();
}

/// The squash-merge check of `git::load` (same options), step by step: `true` when the
/// branch's diff from its merge base has the patch id of a HEAD commit since that base.
fn squash_merged(repo: &Path, name: &str) -> bool {
    let full = format!("refs/heads/{name}");
    let base = stdout(git(repo, &["merge-base", "HEAD", &full]));
    let base = base.trim();
    let diff = stdout(git(repo, &[&["diff"][..], &PLAIN_DIFF, &[base, &full]].concat()));
    if diff.is_empty() {
        return true;
    }
    let id = parse_patch_id(&stdout(git_input(repo, &["patch-id", "--verbatim"], &diff))).expect("a patch id");
    let names =
        stdout(git(repo, &["diff", "--name-only", "-z", "--no-renames", "--ignore-submodules=none", base, &full]));
    let range = format!("{base}..HEAD");
    let mut log_args = [&["log", "-p"][..], &PLAIN_DIFF, &LOG_OPTIONS, &[&range, "--"]].concat();
    let pathspec = first_literal_pathspec(&names).expect("a path");
    log_args.push(&pathspec);
    let log = stdout(git(repo, &log_args));
    parse_patch_ids(&stdout(git_input(repo, &["patch-id", "--verbatim"], &log))).contains(&id)
}

#[test]
fn squash_merges_are_detected_with_real_git() {
    if git_missing() {
        return;
    }
    let base = scratch();
    let repo = base.join("repo");
    let write = |file: &str, text: &str| std::fs::write(repo.join(file), text).unwrap();
    ok(&repo, &["init", "-q", "-b", "main"]);
    // A common setting that fails `log --full-diff` with one path unless `--no-follow`.
    ok(&repo, &["config", "log.follow", "true"]);
    write("a.txt", "one\n");
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "first"]);
    // `squashed`: two commits, squash-merged into main by one commit.
    ok(&repo, &["checkout", "-q", "-b", "squashed"]);
    write("a.txt", "one\ntwo\n");
    ok(&repo, &["commit", "-q", "-am", "two"]);
    write("b.txt", "new\n");
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "b"]);
    // `pending`: a change main never got.
    ok(&repo, &["checkout", "-q", "-b", "pending", "main"]);
    write("c.txt", "pending\n");
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "pending"]);
    ok(&repo, &["checkout", "-q", "main"]);
    write("d.txt", "main moved on\n");
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "on main"]);
    ok(&repo, &["merge", "-q", "--squash", "squashed"]);
    ok(&repo, &["commit", "-q", "-m", "squash merge"]);
    write("a.txt", "one\ntwo\nthree\n");
    ok(&repo, &["commit", "-q", "-am", "after"]);
    // `reverted`: changes and changes back; no net change.
    ok(&repo, &["checkout", "-q", "-b", "reverted"]);
    write("e.txt", "tmp\n");
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "add"]);
    ok(&repo, &["rm", "-q", "e.txt"]);
    ok(&repo, &["commit", "-q", "-m", "remove"]);
    ok(&repo, &["checkout", "-q", "main"]);
    // `indented`: squash-merged, then only its indentation changed on the branch.
    ok(&repo, &["checkout", "-q", "-b", "indented", "main"]);
    write("f.py", "if x:\n  z = 3\n");
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "f"]);
    ok(&repo, &["checkout", "-q", "main"]);
    ok(&repo, &["merge", "-q", "--squash", "indented"]);
    ok(&repo, &["commit", "-q", "-m", "squash f"]);
    ok(&repo, &["checkout", "-q", "indented"]);
    write("f.py", "if x:\n    z = 3\n");
    ok(&repo, &["commit", "-q", "-am", "indent"]);
    // `image`: squash-merged, then its binary file changed on the branch.
    ok(&repo, &["checkout", "-q", "-b", "image", "main"]);
    std::fs::write(repo.join("g.bin"), [0u8, 1, 2, 3]).unwrap();
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "g"]);
    ok(&repo, &["checkout", "-q", "main"]);
    ok(&repo, &["merge", "-q", "--squash", "image"]);
    ok(&repo, &["commit", "-q", "-m", "squash g"]);
    ok(&repo, &["checkout", "-q", "image"]);
    std::fs::write(repo.join("g.bin"), [0u8, 9, 9, 3]).unwrap();
    ok(&repo, &["commit", "-q", "-am", "new image"]);
    // `pictures`: binary files only, squash-merged (their contents are not diffed).
    ok(&repo, &["checkout", "-q", "-b", "pictures", "main"]);
    std::fs::write(repo.join("h.bin"), [0u8, 5, 5, 5]).unwrap();
    ok(&repo, &["rm", "-q", "g.bin"]);
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "pictures"]);
    ok(&repo, &["checkout", "-q", "main"]);
    ok(&repo, &["merge", "-q", "--squash", "pictures"]);
    ok(&repo, &["commit", "-q", "-m", "squash pictures"]);
    // `carried`: squash-merged into `rel`, merged into main, which already had its first
    // file as is (so history simplification of that path alone skips `rel`).
    ok(&repo, &["checkout", "-q", "-b", "carried", "main"]);
    write("c1.txt", "same\n");
    write("c2.txt", "more\n");
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "carried"]);
    ok(&repo, &["checkout", "-q", "-b", "rel", "main"]);
    ok(&repo, &["merge", "-q", "--squash", "carried"]);
    ok(&repo, &["commit", "-q", "-m", "squash carried"]);
    ok(&repo, &["checkout", "-q", "main"]);
    write("c1.txt", "same\n");
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "c1 on main"]);
    ok(&repo, &["merge", "-q", "--no-ff", "-m", "merge rel", "rel"]);
    ok(&repo, &["branch", "-d", "rel"]);

    let unmerged = parse_ref_names(&ok(&repo, &["for-each-ref", "--no-merged=HEAD", REFNAME_FORMAT, "refs/heads"]));
    assert_eq!(
        unmerged.unwrap().into_iter().collect::<Vec<_>>(),
        vec!["carried", "image", "indented", "pending", "pictures", "reverted", "squashed"]
    );
    assert!(!squash_merged(&repo, "indented"), "a whitespace-only change is a change");
    assert!(!squash_merged(&repo, "image"), "a binary change is a change");
    assert!(squash_merged(&repo, "pictures"), "binary files are compared by blob id");
    assert!(squash_merged(&repo, "squashed"));
    assert!(squash_merged(&repo, "carried"), "through a merge");
    assert!(squash_merged(&repo, "reverted"), "no net change");
    assert!(!squash_merged(&repo, "pending"));

    // What deleting relies on: `-d` refuses a squash-merged branch without naming a
    // worktree; `update-ref -d` deletes it only at the expected tip.
    let refused = git(&repo, &["branch", "-d", "squashed"]);
    assert_eq!(refused.status.code(), Some(1));
    let worktrees = ok(&repo, &["worktree", "list", "--porcelain", "-z"]);
    assert!(!names_a_worktree(&String::from_utf8_lossy(&refused.stderr), &worktrees), "{worktrees:?}");
    let tip = ok(&repo, &["rev-parse", "--verify", "--quiet", "refs/heads/squashed"]).trim().to_owned();
    let main = ok(&repo, &["rev-parse", "--verify", "--quiet", "refs/heads/main"]).trim().to_owned();
    let moved = git(&repo, &["update-ref", "--no-deref", "-d", "refs/heads/squashed", &main]);
    assert_eq!(moved.status.code(), Some(1), "another tip is kept");
    ok(&repo, &["update-ref", "--no-deref", "-d", "refs/heads/squashed", &tip]);
    assert!(!git(&repo, &["rev-parse", "--verify", "--quiet", "refs/heads/squashed"]).status.success());

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn branches_of_missing_worktrees_with_real_git() {
    if git_missing() {
        return;
    }
    let base = scratch();
    let repo = base.join("repo");
    ok(&repo, &["init", "-q", "-b", "main"]);
    ok(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    for name in ["stale", "live", "locked"] {
        ok(&repo, &["branch", name]);
        ok(&repo, &["worktree", "add", "-q", base.join(name).to_str().unwrap(), name]);
    }
    ok(&repo, &["worktree", "lock", "--reason", "on a usb stick", base.join("locked").to_str().unwrap()]);
    std::fs::remove_dir_all(base.join("stale")).unwrap();
    std::fs::remove_dir_all(base.join("locked")).unwrap();

    let prunable = parse_prunable_worktrees(&ok(&repo, &["worktree", "list", "--porcelain"]));
    let branches = parse_branches(&ok(&repo, &["for-each-ref", BRANCH_FORMAT, "refs/heads"])).unwrap();
    let stale = branches.iter().find(|b| b.name == "stale").unwrap();
    assert_eq!(prunable.len(), 1, "{prunable:?}");
    assert!(stale.has_stale_worktree(&prunable), "{stale:?} vs {prunable:?}");
    assert_eq!(candidate_names(&branches, &prunable), vec!["stale"], "locked and live worktrees stay hidden");

    // What deleting relies on: `-d` refuses until `git worktree prune`.
    assert_eq!(git(&repo, &["branch", "-d", "stale"]).status.code(), Some(1));
    ok(&repo, &["worktree", "prune"]);
    ok(&repo, &["branch", "-d", "stale"]);
    assert_eq!(git(&repo, &["branch", "-d", "locked"]).status.code(), Some(1), "a locked worktree is kept");

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn git_keeps_its_own_delete_guards_with_real_git() {
    if git_missing() {
        return;
    }
    let base = scratch();
    let repo = base.join("repo");
    ok(&repo, &["init", "-q", "-b", "main"]);
    ok(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let main = ok(&repo, &["rev-parse", "main"]).trim().to_owned();

    // A symbolic branch: `-d` deletes the alias only, and prints its target, not a tip.
    ok(&repo, &["symbolic-ref", "refs/heads/alias", "refs/heads/main"]);
    let deleted = ok(&repo, &["-c", "core.abbrev=40", "branch", "-d", "alias"]);
    assert_eq!(parse_deleted_tip(&deleted), None, "{deleted}");
    assert_eq!(ok(&repo, &["rev-parse", "--verify", "--quiet", "refs/heads/main"]).trim(), main, "main is kept");

    // A branch being rebased: HEAD is detached, so it looks like a candidate (no
    // worktree), and is reachable from HEAD; git still refuses to delete it.
    ok(&repo, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(repo.join("file"), "x").unwrap();
    ok(&repo, &["add", "file"]);
    ok(&repo, &["commit", "-q", "-m", "on feature"]);
    assert!(!git(&repo, &["rebase", "--exec", "false", "main"]).status.success(), "stops after the pick");
    let branches = parse_branches(&ok(&repo, &["for-each-ref", BRANCH_FORMAT, "refs/heads"])).unwrap();
    assert!(candidate_names(&branches, &BTreeSet::new()).contains(&"feature".to_owned()));
    assert!(git(&repo, &["merge-base", "--is-ancestor", "refs/heads/feature", "HEAD"]).status.success());
    let refused = git(&repo, &["branch", "-d", "feature"]);
    assert_eq!(refused.status.code(), Some(1));
    let worktrees = ok(&repo, &["worktree", "list", "--porcelain", "-z"]);
    assert!(names_a_worktree(&String::from_utf8_lossy(&refused.stderr), &worktrees), "in use: {refused:?}");
    ok(&repo, &["rebase", "--abort"]);

    // Checked out in another worktree, and not merged: git names that worktree.
    ok(&repo, &["checkout", "-q", "main"]);
    ok(&repo, &["worktree", "add", "-q", base.join("other").to_str().unwrap(), "feature"]);
    let refused = git(&repo, &["branch", "-d", "feature"]);
    assert_eq!(refused.status.code(), Some(1));
    let worktrees = ok(&repo, &["worktree", "list", "--porcelain", "-z"]);
    assert!(names_a_worktree(&String::from_utf8_lossy(&refused.stderr), &worktrees), "in use: {refused:?}");

    std::fs::remove_dir_all(&base).ok();
}
