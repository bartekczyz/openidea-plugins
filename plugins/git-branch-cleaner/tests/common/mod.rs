//! A mock IDE with a scripted git, shared by the integration tests.
#![allow(dead_code)]

use git_branch_cleaner::BranchCleaner;
use git_branch_cleaner::git::{LOG_OPTIONS, PLAIN_DIFF};
use openidea_plugin::mock::MockHost;
use openidea_plugin::views::{Body, FieldValue, View, Views};
use openidea_plugin::{Error, ProcessOutput, RepositoryInfo};
use std::cell::RefCell;
use std::rc::Rc;

pub const ROOT: &str = "/repo";

/// One local branch of the scripted repository.
#[derive(Clone, Debug)]
pub struct FakeBranch {
    pub name: String,
    pub head: bool,
    pub upstream: String,
    pub track: String,
    pub worktree: String,
    /// Reachable from HEAD.
    pub merged: bool,
    /// Not reachable, but its changes were squash-merged into a HEAD commit.
    pub squashed: bool,
    /// Its tree equals its merge base's (no net change).
    pub empty_diff: bool,
    /// Its worktree folder is gone (`prunable` in `git worktree list`).
    pub stale_worktree: bool,
    /// Other files it changes besides the one named like it.
    pub more_files: usize,
    pub sha: String,
}

pub fn branch(name: &str) -> FakeBranch {
    FakeBranch {
        name: name.into(),
        head: false,
        upstream: String::new(),
        track: String::new(),
        worktree: String::new(),
        merged: true,
        squashed: false,
        empty_diff: false,
        stale_worktree: false,
        more_files: 0,
        sha: fake_sha(name),
    }
}

/// The merge base of every branch with HEAD in the scripted repository.
pub const MERGE_BASE: &str = "00000000000000000000000000000000000000bb";

/// What HEAD points at in the scripted repository.
pub const HEAD_SHA: &str = "000000000000000000000000000000000000000a";

/// The scripted patch id of a branch's changes.
pub fn patch_id(name: &str) -> String {
    fake_sha(name).replacen('0', "f", 1)
}

/// A distinct 40-hex object id per name: the name's bytes in hex, zero-padded on the left.
pub fn fake_sha(name: &str) -> String {
    let hex: String = name.bytes().map(|b| format!("{b:02x}")).collect();
    assert!(hex.len() <= 40, "branch name too long for a fake sha: {name}");
    format!("{hex:0>40}")
}

impl FakeBranch {
    pub fn head(mut self) -> Self {
        self.head = true;
        self.worktree = ROOT.into();
        self
    }
    pub fn upstream(mut self, upstream: &str, track: &str) -> Self {
        self.upstream = upstream.into();
        self.track = track.into();
        self
    }
    pub fn worktree(mut self, path: &str) -> Self {
        self.worktree = path.into();
        self
    }
    pub fn unmerged(mut self) -> Self {
        self.merged = false;
        self
    }
    /// Checked out in a worktree whose folder was deleted.
    pub fn stale_worktree(mut self, path: &str) -> Self {
        self.worktree = path.into();
        self.stale_worktree = true;
        self
    }
    pub fn squashed(mut self) -> Self {
        self.merged = false;
        self.squashed = true;
        self
    }
    pub fn empty_diff(mut self) -> Self {
        self.merged = false;
        self.empty_diff = true;
        self
    }
}

/// The scripted git: answers the commands the plugin runs from `branches`.
#[derive(Debug)]
pub struct FakeGit {
    pub version: String,
    pub branches: Vec<FakeBranch>,
    /// stderr of a failing `for-each-ref --no-merged=HEAD`.
    pub unmerged_error: Option<String>,
    /// Branch whose `git branch -d` fails for another reason, with this stderr.
    pub delete_error: Option<(String, String)>,
    /// Branch whose restore (`git branch <name> <sha>`) is cancelled by the host.
    pub restore_cancelled: Option<String>,
    /// Branch whose `git diff` against its merge base fails (squash check).
    pub diff_error: Option<String>,
    /// `git worktree list` fails.
    pub worktree_list_fails: bool,
    /// stderr of a failing `git worktree prune`.
    pub prune_error: Option<String>,
    /// `git worktree prune` is cancelled by the host.
    pub prune_cancelled: bool,
    /// `(command, branch, merged)`: once that git command has answered, the branch moves
    /// to a new commit, reachable from HEAD or not (another process in the meantime).
    pub advance_after: Option<(String, String, bool)>,
    /// `(command, branch)`: once that git command has answered, the branch is checked
    /// out in the worktree `/repo-new` (another process in the meantime).
    pub check_out_after: Option<(String, String)>,
}

impl Default for FakeGit {
    fn default() -> Self {
        Self {
            version: "git version 2.54.0\n".into(),
            branches: Vec::new(),
            unmerged_error: None,
            delete_error: None,
            restore_cancelled: None,
            diff_error: None,
            worktree_list_fails: false,
            prune_error: None,
            prune_cancelled: false,
            advance_after: None,
            check_out_after: None,
        }
    }
}

fn ok(stdout: String) -> Result<ProcessOutput, Error> {
    Ok(ProcessOutput { status: Some(0), stdout, stderr: String::new() })
}

fn exit(code: i32, stderr: &str) -> Result<ProcessOutput, Error> {
    Ok(ProcessOutput { status: Some(code), stdout: String::new(), stderr: stderr.into() })
}

impl FakeGit {
    fn find(&self, name: &str) -> Option<&FakeBranch> {
        self.branches.iter().find(|b| b.name == name)
    }

    /// The branch `rev` names: `refs/heads/<name>` or its tip.
    fn resolve(&self, rev: &str) -> Option<&FakeBranch> {
        match rev.strip_prefix("refs/heads/") {
            Some(name) => self.find(name),
            None => self.branches.iter().find(|b| b.sha == rev),
        }
    }

    pub fn run(&mut self, args: &[String], stdin: Option<&str>) -> Result<ProcessOutput, Error> {
        // The host's limits on a command (`MAX_ARGS`, `MAX_ARG_BYTES`).
        if args.len() > 256 || args.iter().any(|a| a.len() > 4096) {
            return Err(Error::Invalid("at most 256 arguments of at most 4096 bytes".into()));
        }
        let answer = self.answer(args, stdin);
        if self.advance_after.as_ref().is_some_and(|(command, ..)| args.get(2) == Some(command)) {
            let (_, name, merged) = self.advance_after.take().unwrap();
            let b = self.branches.iter_mut().find(|b| b.name == name).unwrap();
            (b.sha, b.merged, b.squashed) = (fake_sha("advanced"), merged, false);
        }
        if self.check_out_after.as_ref().is_some_and(|(command, _)| args.get(2) == Some(command)) {
            let (_, name) = self.check_out_after.take().unwrap();
            self.branches.iter_mut().find(|b| b.name == name).unwrap().worktree = "/repo-new".into();
        }
        answer
    }

    fn answer(&mut self, args: &[String], stdin: Option<&str>) -> Result<ProcessOutput, Error> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let ["-C", ROOT, rest @ ..] = args.as_slice() else { panic!("git without -C {ROOT}: {args:?}") };
        let rest = without_plain_diff(rest);
        match rest.as_slice() {
            ["version"] => ok(self.version.clone()),
            ["for-each-ref", rest @ ..] => self.for_each_ref(rest),
            ["rev-parse", "--verify", "--quiet", rev] => self.rev_parse(rev),
            ["merge-base", rest @ ..] => self.merge_base(rest),
            ["-c", "core.abbrev=40", "branch", "-d", name] => self.delete(name),
            ["worktree", rest @ ..] => self.worktree(rest),
            ["update-ref", "--no-deref", "-d", full, expected] => self.update_ref(full, expected),
            ["config", "--remove-section", section] => exit(128, &format!("fatal: no such section: {section}")),
            ["diff", rest @ ..] => self.diff(rest),
            ["log", "-p", rest @ ..] => self.log_patches(rest),
            ["patch-id", "--verbatim"] => patch_ids(stdin.expect("patch-id reads stdin")),
            ["branch", name, sha] => self.restore(name, sha),
            other => unexpected(other),
        }
    }

    fn for_each_ref(&self, args: &[&str]) -> Result<ProcessOutput, Error> {
        match args {
            [format, "refs/heads"] if format.starts_with("--format=%(refname)%09") => {
                let mut sorted = self.branches.clone();
                sorted.sort_by(|a, b| a.name.cmp(&b.name));
                ok(sorted
                    .iter()
                    .map(|b| {
                        let head = if b.head { "*" } else { " " };
                        format!("refs/heads/{}\t{head}\t{}\t{}\t{}\n", b.name, b.upstream, b.track, b.worktree)
                    })
                    .collect())
            }
            ["--no-merged=HEAD", "--format=%(refname)", "refs/heads"] => match &self.unmerged_error {
                Some(stderr) => exit(128, stderr),
                None => {
                    ok(self.branches.iter().filter(|b| !b.merged).map(|b| format!("refs/heads/{}\n", b.name)).collect())
                }
            },
            other => unexpected(other),
        }
    }

    fn rev_parse(&self, rev: &str) -> Result<ProcessOutput, Error> {
        if rev == "HEAD" {
            return ok(format!("{HEAD_SHA}\n"));
        }
        match rev.strip_prefix("refs/heads/").and_then(|n| self.find(n)) {
            Some(b) => ok(format!("{}\n", b.sha)),
            None => exit(1, ""),
        }
    }

    fn merge_base(&self, args: &[&str]) -> Result<ProcessOutput, Error> {
        match args {
            ["--is-ancestor", tip, "HEAD"] => match self.resolve(tip) {
                Some(b) if b.merged => exit(0, ""),
                Some(_) => exit(1, ""),
                None => exit(128, "fatal: Not a valid object name"),
            },
            ["HEAD" | HEAD_SHA, tip] => match self.resolve(tip) {
                Some(_) => ok(format!("{MERGE_BASE}\n")),
                None => exit(128, "fatal: Not a valid object name"),
            },
            other => unexpected(other),
        }
    }

    /// `git branch -d <name>`.
    fn delete(&mut self, name: &str) -> Result<ProcessOutput, Error> {
        if let Some((failing, stderr)) = &self.delete_error
            && failing == name
        {
            return exit(1, stderr);
        }
        match self.find(name) {
            Some(b) if !b.worktree.is_empty() => {
                exit(1, &format!("error: cannot delete branch '{name}' used by worktree at '{}'", b.worktree))
            }
            Some(b) if b.merged => {
                let sha = b.sha.clone();
                self.branches.retain(|b| b.name != name);
                ok(format!("Deleted branch {name} (was {sha}).\n"))
            }
            Some(_) => exit(1, &format!("error: the branch '{name}' is not fully merged")),
            None => exit(1, &format!("error: branch '{name}' not found")),
        }
    }

    fn worktree(&mut self, args: &[&str]) -> Result<ProcessOutput, Error> {
        match args {
            ["list", "--porcelain"] => self.worktree_list(),
            ["list", "--porcelain", "-z"] => self.worktree_list_z(),
            ["prune"] => self.worktree_prune(),
            other => unexpected(other),
        }
    }

    fn worktree_list(&self) -> Result<ProcessOutput, Error> {
        if self.worktree_list_fails {
            return exit(129, "error: unknown option `porcelain'");
        }
        let mut sorted: Vec<&FakeBranch> = self.branches.iter().filter(|b| !b.worktree.is_empty()).collect();
        sorted.sort_by_key(|b| !b.head);
        ok(sorted
            .iter()
            .map(|b| {
                let prunable =
                    if b.stale_worktree { "prunable gitdir file points to non-existent location\n" } else { "" };
                format!("worktree {}\nHEAD {}\nbranch refs/heads/{}\n{prunable}\n", b.worktree, b.sha, b.name)
            })
            .collect())
    }

    fn worktree_list_z(&self) -> Result<ProcessOutput, Error> {
        if self.worktree_list_fails {
            return exit(129, "error: unknown switch `z'");
        }
        let worktrees = self.branches.iter().filter(|b| !b.worktree.is_empty());
        ok(worktrees
            .map(|b| format!("worktree {}\0HEAD {}\0branch refs/heads/{}\0\0", b.worktree, b.sha, b.name))
            .collect())
    }

    fn worktree_prune(&mut self) -> Result<ProcessOutput, Error> {
        if self.prune_cancelled {
            return Err(Error::Cancelled);
        }
        if let Some(stderr) = &self.prune_error {
            return exit(128, stderr);
        }
        for b in self.branches.iter_mut().filter(|b| b.stale_worktree) {
            b.worktree.clear();
            b.stale_worktree = false;
        }
        ok(String::new())
    }

    fn update_ref(&mut self, full: &str, expected: &str) -> Result<ProcessOutput, Error> {
        let Some(b) = self.resolve(full) else {
            return exit(1, &format!("error: cannot lock ref '{full}': unable to resolve reference '{full}'"));
        };
        if b.sha != expected {
            return exit(1, &format!("error: cannot lock ref '{full}': is at {} but expected {expected}", b.sha));
        }
        let name = b.name.clone();
        self.branches.retain(|b| b.name != name);
        ok(String::new())
    }

    fn diff(&self, args: &[&str]) -> Result<ProcessOutput, Error> {
        match args {
            [MERGE_BASE, tip] => {
                let Some(b) = self.resolve(tip) else { return exit(128, "fatal: bad revision") };
                let name = &b.name;
                if self.diff_error.as_ref() == Some(name) {
                    return exit(128, "fatal: bad object");
                }
                if b.empty_diff { ok(String::new()) } else { ok(format!("diff --git a/{name} b/{name}\n+change\n")) }
            }
            ["--name-only", "-z", "--no-renames", "--ignore-submodules=none", MERGE_BASE, tip] => {
                let b = self.resolve(tip).expect("a branch");
                ok((0..b.more_files).fold(format!("{}\0", b.name), |names, i| format!("{names}other-{i}\0")))
            }
            other => unexpected(other),
        }
    }

    /// `git log -p` of HEAD's commits since the merge base, path-limited: the commits
    /// touching those paths (a branch changes the file named like it), whole.
    fn log_patches(&self, args: &[&str]) -> Result<ProcessOutput, Error> {
        let ["--no-follow", "--full-history", "--full-diff", "--format=commit%x20%H", range, "--", paths @ ..] = args
        else {
            return unexpected(args);
        };
        if ![format!("{MERGE_BASE}..HEAD"), format!("{MERGE_BASE}..{HEAD_SHA}")].contains(&range.to_string()) {
            return unexpected(args);
        }
        let touches = |b: &FakeBranch| paths.contains(&format!(":(literal){}", b.name).as_str());
        let mut text = String::new();
        for b in self.branches.iter().filter(|b| b.squashed && touches(b)) {
            text.push_str(&format!("commit {}\n\ndiff --git a/{} b/{}\n+change\n", fake_sha("squash"), b.name, b.name));
        }
        ok(text)
    }

    /// `git branch <name> <sha>`.
    fn restore(&mut self, name: &str, sha: &str) -> Result<ProcessOutput, Error> {
        if self.restore_cancelled.as_deref() == Some(name) {
            return Err(Error::Cancelled);
        }
        if self.find(name).is_some() {
            return exit(128, &format!("fatal: a branch named '{name}' already exists"));
        }
        self.branches.push(FakeBranch { sha: sha.to_owned(), ..branch(name) });
        ok(String::new())
    }
}

/// `diff` / `log -p` of patches always carry PLAIN_DIFF right after the command;
/// returns the arguments without it.
fn without_plain_diff<'a>(rest: &[&'a str]) -> Vec<&'a str> {
    let command_len = match rest {
        ["diff", "--name-only", ..] => return rest.to_vec(),
        ["diff", ..] => 1,
        ["log", "-p", ..] => 2,
        _ => return rest.to_vec(),
    };
    let (command, tail) = rest.split_at(command_len);
    let Some(tail) = tail.strip_prefix(&PLAIN_DIFF[..]) else { panic!("diff without PLAIN_DIFF: {rest:?}") };
    [command, tail].concat()
}

/// `git patch-id --verbatim`: one id per diff; the commit is the preceding `commit`
/// line, zeros without one.
fn patch_ids(stdin: &str) -> Result<ProcessOutput, Error> {
    let mut commit = "0".repeat(40);
    let mut out = String::new();
    for line in stdin.lines() {
        if let Some(sha) = line.strip_prefix("commit ") {
            commit = sha.to_owned();
        } else if let Some(rest) = line.strip_prefix("diff --git a/") {
            let name = rest.split(' ').next().unwrap();
            out.push_str(&format!("{} {commit}\n", patch_id(name)));
        }
    }
    ok(out)
}

fn unexpected(args: &[&str]) -> Result<ProcessOutput, Error> {
    panic!("unexpected git call: {args:?}")
}

/// A mock IDE whose project `/repo` is one git repository answered by `git`.
pub fn install(git: FakeGit) -> (MockHost, Rc<RefCell<FakeGit>>) {
    let host = MockHost::install().with_capabilities(&["project.read", "vcs.read", "process:git", "storage"]);
    host.set_project_root(Some(ROOT));
    host.set_vcs_repositories(vec![RepositoryInfo { root: ROOT.into(), ..Default::default() }]);
    let git = Rc::new(RefCell::new(git));
    let handler = git.clone();
    host.on_process("git", move |args, stdin| handler.borrow_mut().run(args, stdin));
    (host, git)
}

/// The usual repository: current `main`, plus every kind of branch.
pub fn sample() -> FakeGit {
    FakeGit {
        branches: vec![
            branch("main").head().upstream("refs/remotes/origin/main", ""),
            branch("zeta"),
            branch("alpha").unmerged(),
            branch("gone").upstream("refs/remotes/origin/gone", "[gone]"),
            branch("tracked").upstream("refs/remotes/origin/tracked", "[ahead 1]"),
            branch("in-worktree").worktree("/repo-wt"),
        ],
        ..FakeGit::default()
    }
}

/// `(name, checked)` of the rendered checkboxes, or the message when there are none.
pub fn rows(plugin: &mut BranchCleaner, host: &MockHost) -> Result<Vec<(String, bool)>, String> {
    let view: View = plugin.render(git_branch_cleaner::VIEW, None, &host.invocation()).unwrap();
    match view.body {
        Body::Form(fields) => Ok(fields
            .into_iter()
            .filter_map(|f| match f.value {
                FieldValue::Checkbox(checked) => Some((f.label, checked)),
                _ => None,
            })
            .collect()),
        Body::Message(text) => Err(text),
        other => panic!("unexpected body {other:?}"),
    }
}

/// The read-only squash-merge check of one branch while listing (by ref names).
pub fn squash_check(name: &str) -> Vec<Vec<String>> {
    squash_check_of("HEAD", &format!("refs/heads/{name}"))
}

/// The squash-merge check before deleting: of HEAD's and the branch's object ids.
pub fn pinned_squash_check(name: &str) -> Vec<Vec<String>> {
    squash_check_of(HEAD_SHA, &fake_sha(name))
}

fn squash_check_of(head: &str, tip: &str) -> Vec<Vec<String>> {
    vec![
        strings(&["merge-base", head, tip]),
        strings(&[&["diff"][..], &PLAIN_DIFF, &[MERGE_BASE, tip]].concat()),
        strings(&["patch-id", "--verbatim"]),
    ]
}

/// Lists the patch ids of HEAD's commits since the merge base that touch `name`'s paths.
pub fn head_patch_ids(name: &str) -> Vec<Vec<String>> {
    head_patch_ids_of("HEAD", &format!("refs/heads/{name}"), name)
}

/// [`head_patch_ids`] before deleting: of HEAD's and the branch's object ids.
pub fn pinned_head_patch_ids(name: &str) -> Vec<Vec<String>> {
    head_patch_ids_of(HEAD_SHA, &fake_sha(name), name)
}

fn head_patch_ids_of(head: &str, tip: &str, name: &str) -> Vec<Vec<String>> {
    let range = format!("{MERGE_BASE}..{head}");
    let path = format!(":(literal){name}");
    vec![
        strings(&["diff", "--name-only", "-z", "--no-renames", "--ignore-submodules=none", MERGE_BASE, tip]),
        strings(&[&["log", "-p"][..], &PLAIN_DIFF, &LOG_OPTIONS, &[&range, "--", &path]].concat()),
        strings(&["patch-id", "--verbatim"]),
    ]
}

pub fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// `git` arguments after `-C /repo`, in call order.
pub fn git_calls(host: &MockHost) -> Vec<Vec<String>> {
    host.process_runs().into_iter().map(|r| r.args[2..].to_vec()).collect()
}

pub fn row(name: &str, checked: bool) -> (String, bool) {
    (name.to_owned(), checked)
}
