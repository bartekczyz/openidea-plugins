//! Parsing git's machine-readable output, and checks on values passed to git.
//! Pure: no host calls.

use openidea_plugin::ProcessOutput;
use std::collections::BTreeSet;

/// Oldest git with every command and format atom used here (`%(worktreepath)`).
const MIN_GIT: (u32, u32) = (2, 23);

/// `git for-each-ref` format of the branch listing: full refname, HEAD marker (`*` or
/// space), upstream refname, upstream track (`[gone]`, `[ahead 1]`, …) and the path of
/// the worktree that has the branch checked out. TAB-separated: refnames cannot contain
/// TAB, and the path, which can, comes last.
pub const BRANCH_FORMAT: &str = "--format=%(refname)%09%(HEAD)%09%(upstream)%09%(upstream:track)%09%(worktreepath)";

/// `git for-each-ref` format of the not-merged listing: one full refname per line.
pub const REFNAME_FORMAT: &str = "--format=%(refname)";

const HEADS: &str = "refs/heads/";

/// `(major, minor)` from `git version` output such as
/// `git version 2.39.3 (Apple Git-145)` or `git version 2.45.1.windows.1`.
pub(crate) fn parse_git_version(stdout: &str) -> Option<(u32, u32)> {
    let rest = stdout.trim().strip_prefix("git version ")?;
    let mut numbers = rest.split(|c: char| !c.is_ascii_digit());
    let major = numbers.next()?.parse().ok()?;
    let minor = numbers.next()?.parse().ok()?;
    Some((major, minor))
}

/// Whether this plugin can work with that git version.
pub(crate) fn is_supported(version: (u32, u32)) -> bool {
    version >= MIN_GIT
}

/// One line of the [`BRANCH_FORMAT`] listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalBranch {
    /// Short name, e.g. `feature/x`.
    pub name: String,
    /// Checked out in the current worktree.
    pub is_head: bool,
    /// Configured upstream refname; empty when none.
    pub upstream: String,
    /// `%(upstream:track)`: `[gone]` when the upstream ref no longer exists.
    pub track: String,
    /// Worktree that has the branch checked out; empty when none.
    pub worktree: String,
}

impl LocalBranch {
    /// Offered for deletion: no upstream or a gone one, and not checked out anywhere
    /// but in a worktree whose folder is gone (one of the `prunable` worktree paths).
    fn is_candidate(&self, prunable: &BTreeSet<String>) -> bool {
        !self.is_head
            && (self.worktree.is_empty() || prunable.contains(&self.worktree))
            && (self.upstream.is_empty() || self.track == "[gone]")
    }

    /// Checked out in a worktree whose folder is gone: `git branch -d` refuses it until
    /// `git worktree prune`.
    pub fn has_stale_worktree(&self, prunable: &BTreeSet<String>) -> bool {
        !self.worktree.is_empty() && prunable.contains(&self.worktree)
    }
}

/// Parses the [`BRANCH_FORMAT`] listing. Any unexpected line is an error (fail closed).
pub fn parse_branches(stdout: &str) -> Result<Vec<LocalBranch>, String> {
    stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let fields: Vec<&str> = line.splitn(5, '\t').collect();
            let &[refname, head, upstream, track, worktree] = fields.as_slice() else {
                return Err(format!("unexpected git output: {line}"));
            };
            Ok(LocalBranch {
                name: short_name(refname)?,
                is_head: head == "*",
                upstream: upstream.to_owned(),
                track: track.to_owned(),
                worktree: worktree.to_owned(),
            })
        })
        .collect()
}

/// Names of the candidates, sorted (byte order, as git sorts refnames).
pub fn candidate_names(branches: &[LocalBranch], prunable: &BTreeSet<String>) -> Vec<String> {
    let mut names: Vec<String> = branches.iter().filter(|b| b.is_candidate(prunable)).map(|b| b.name.clone()).collect();
    names.sort();
    names
}

/// Paths of the worktrees `git worktree list --porcelain` marks `prunable` (their folder
/// is gone). The output is blocks separated by blank lines: `worktree <path>`, `HEAD`,
/// `branch <ref>` or `detached`, and optional `bare`, `locked [reason]`, `prunable [reason]`.
/// A locked worktree is never prunable.
pub fn parse_prunable_worktrees(stdout: &str) -> BTreeSet<String> {
    let mut prunable = BTreeSet::new();
    let mut path: Option<&str> = None;
    for line in stdout.lines() {
        if line.is_empty() {
            path = None;
        } else if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(p);
        } else if (line == "prunable" || line.starts_with("prunable "))
            && let Some(p) = path
        {
            prunable.insert(p.to_owned());
        }
    }
    prunable
}

/// Whether `stderr` of a refused `git branch -d` names a worktree of `list` (`git
/// worktree list --porcelain -z`): git refuses a branch in use (checked out, rebased or
/// bisected there) by naming that worktree, in any language; no other refusal names one.
pub fn names_a_worktree(stderr: &str, list: &str) -> bool {
    list.split('\0')
        .filter_map(|item| item.strip_prefix("worktree "))
        .any(|path| !path.is_empty() && stderr.contains(path))
}

/// Parses a [`REFNAME_FORMAT`] listing into short branch names.
pub fn parse_ref_names(stdout: &str) -> Result<BTreeSet<String>, String> {
    stdout.lines().filter(|line| !line.is_empty()).map(short_name).collect()
}

fn short_name(refname: &str) -> Result<String, String> {
    match refname.strip_prefix(HEADS) {
        Some(name) if !name.is_empty() => Ok(name.to_owned()),
        _ => Err(format!("unexpected ref: {refname}")),
    }
}

/// The id `git patch-id --stable` printed for one diff: the first word of its output.
/// `None` when it printed none (an empty or unparseable diff).
pub fn parse_patch_id(stdout: &str) -> Option<String> {
    stdout.split_whitespace().next().filter(|id| is_object_id(id)).map(str::to_owned)
}

/// The patch ids `git patch-id --stable` printed for a log: the first word of every
/// `<patch-id> <commit>` line.
pub fn parse_patch_ids(stdout: &str) -> BTreeSet<String> {
    stdout
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|id| is_object_id(id))
        .map(str::to_owned)
        .collect()
}

/// Longest argument the host passes to a process (`MAX_ARG_BYTES`).
const MAX_ARG_BYTES: usize = 4096;

/// A literal pathspec (`:(literal)<path>`, no glob magic) for the first of the
/// NUL-separated paths of `git diff --name-only -z` that fits in one argument.
pub fn first_literal_pathspec(stdout: &str) -> Option<String> {
    stdout
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(|p| format!(":(literal){p}"))
        .find(|spec| spec.len() <= MAX_ARG_BYTES)
}

/// The process exited with status 0.
pub(crate) fn succeeded(out: &ProcessOutput) -> bool {
    out.status == Some(0)
}

/// What to tell the user about a failed git run: its stderr, else its stdout, else the status.
pub(crate) fn failure_message(out: &ProcessOutput) -> String {
    let text = if out.stderr.trim().is_empty() { out.stdout.trim() } else { out.stderr.trim() };
    match (text.is_empty(), out.status) {
        (false, _) => text.to_owned(),
        (true, Some(code)) => format!("git exited with status {code}"),
        (true, None) => "git was terminated by a signal".to_owned(),
    }
}

/// A branch name that is safe to pass to git as an argument. Like git's own refname
/// rule, only ASCII whitespace and control characters are refused, so any branch git
/// could create (e.g. with a no-break space) can be restored.
pub(crate) fn is_safe_branch_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && !name.chars().any(|c| c.is_ascii_whitespace() || c.is_ascii_control())
}

/// The tip `git -c core.abbrev=<n> branch -d|-D <name>` says it deleted
/// ("Deleted branch <name> (was <id>).", in any language): the last full object id in
/// its output, so a branch named like one does not count. `None` for a symbolic branch,
/// which prints its target instead.
pub fn parse_deleted_tip(stdout: &str) -> Option<String> {
    stdout.split(|c: char| !c.is_ascii_hexdigit()).rfind(|word| is_object_id(word)).map(str::to_owned)
}

/// A full SHA-1 (40) or SHA-256 (64) object id in hex.
pub(crate) fn is_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_worktree_git_names() {
        let list = "worktree /repo\0HEAD 1\0branch refs/heads/main\0\0worktree /wt/feat\0HEAD 2\0detached\0\0";
        let in_use = "error: cannot delete branch 'feat' used by worktree at '/wt/feat'\n";
        assert!(names_a_worktree(in_use, list));
        assert!(names_a_worktree("błąd: gałąź „feat” jest używana w „/wt/feat”", list), "in any language");
        assert!(!names_a_worktree("error: the branch 'feat' is not fully merged\n", list));
        assert!(!names_a_worktree(in_use, ""), "no worktrees listed");
        assert!(!names_a_worktree(in_use, "worktree \0\0"), "an empty path names nothing");
    }

    fn out(status: Option<i32>, stdout: &str, stderr: &str) -> ProcessOutput {
        ProcessOutput { status, stdout: stdout.into(), stderr: stderr.into() }
    }

    #[test]
    fn parses_git_versions() {
        assert_eq!(parse_git_version("git version 2.39.3 (Apple Git-145)\n"), Some((2, 39)));
        assert_eq!(parse_git_version("git version 2.45.1.windows.1"), Some((2, 45)));
        assert_eq!(parse_git_version("git version 2.23.0"), Some((2, 23)));
        assert_eq!(parse_git_version("git version 3"), None);
        assert_eq!(parse_git_version("hg version 2.30"), None);
        assert_eq!(parse_git_version(""), None);
    }

    #[test]
    fn supports_git_2_23_and_newer() {
        assert!(!is_supported((2, 22)));
        assert!(!is_supported((1, 99)));
        assert!(is_supported((2, 23)));
        assert!(is_supported((2, 54)));
        assert!(is_supported((3, 0)));
    }

    #[test]
    fn parses_the_branch_listing() {
        let stdout = "refs/heads/main\t*\trefs/remotes/origin/main\t\t\n\
                      refs/heads/feature/x\t \t\t\t\n\
                      refs/heads/old\t \trefs/remotes/origin/old\t[gone]\t\n\
                      refs/heads/wt\t \t\t\t/tmp/my\tworktree\n";
        let branches = parse_branches(stdout).unwrap();
        assert_eq!(branches.len(), 4);
        assert_eq!(
            branches[0],
            LocalBranch {
                name: "main".into(),
                is_head: true,
                upstream: "refs/remotes/origin/main".into(),
                track: String::new(),
                worktree: String::new(),
            }
        );
        assert_eq!(branches[1].name, "feature/x");
        assert!(!branches[1].is_head);
        assert_eq!(branches[2].track, "[gone]");
        assert_eq!(branches[3].worktree, "/tmp/my\tworktree");
    }

    #[test]
    fn parses_crlf_and_empty_output() {
        assert_eq!(parse_branches("").unwrap(), vec![]);
        let branches = parse_branches("refs/heads/a\t \t\t\t\r\n").unwrap();
        assert_eq!(branches[0].name, "a");
        assert_eq!(branches[0].worktree, "");
    }

    #[test]
    fn rejects_unexpected_branch_lines() {
        assert!(parse_branches("refs/heads/a\t \t\n").is_err());
        assert!(parse_branches("refs/tags/v1\t \t\t\t\n").is_err());
        assert!(parse_branches("refs/heads/\t \t\t\t\n").is_err());
    }

    fn branch(name: &str, head: bool, upstream: &str, track: &str, worktree: &str) -> LocalBranch {
        LocalBranch {
            name: name.into(),
            is_head: head,
            upstream: upstream.into(),
            track: track.into(),
            worktree: worktree.into(),
        }
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn classifies_candidates() {
        let none = BTreeSet::new();
        assert!(branch("local", false, "", "", "").is_candidate(&none), "no upstream");
        assert!(branch("gone", false, "refs/remotes/origin/gone", "[gone]", "").is_candidate(&none), "upstream gone");
        assert!(!branch("live", false, "refs/remotes/origin/live", "", "").is_candidate(&none), "live upstream");
        assert!(!branch("ahead", false, "refs/remotes/origin/ahead", "[ahead 2]", "").is_candidate(&none));
        assert!(!branch("current", true, "", "", "/repo").is_candidate(&none), "current branch");
        assert!(!branch("current", true, "", "", "").is_candidate(&none), "HEAD marker alone excludes");
        assert!(!branch("other-wt", false, "", "", "/repo-wt").is_candidate(&none), "checked out in another worktree");
        assert!(!branch("gone-wt", false, "refs/remotes/o/g", "[gone]", "/wt").is_candidate(&none));
    }

    #[test]
    fn branches_of_prunable_worktrees_are_candidates() {
        let prunable = set(&["/gone-wt"]);
        let stale = branch("stale", false, "refs/remotes/o/s", "[gone]", "/gone-wt");
        assert!(stale.is_candidate(&prunable));
        assert!(stale.has_stale_worktree(&prunable));
        let live = branch("live-wt", false, "", "", "/live-wt");
        assert!(!live.is_candidate(&prunable), "its worktree is still there");
        assert!(!live.has_stale_worktree(&prunable));
        assert!(!branch("tracked", false, "refs/remotes/o/t", "", "/gone-wt").is_candidate(&prunable), "live upstream");
        assert!(!branch("current", true, "", "", "/gone-wt").is_candidate(&prunable));
        assert!(!branch("local", false, "", "", "").has_stale_worktree(&prunable));
    }

    #[test]
    fn candidate_names_are_sorted() {
        let branches = vec![
            branch("zeta", false, "", "", ""),
            branch("main", true, "", "", "/repo"),
            branch("Alpha", false, "", "", ""),
            branch("alpha", false, "", "", ""),
            branch("tracked", false, "refs/remotes/origin/tracked", "", ""),
            branch("stale", false, "", "", "/gone-wt"),
        ];
        assert_eq!(candidate_names(&branches, &BTreeSet::new()), vec!["Alpha", "alpha", "zeta"]);
        assert_eq!(candidate_names(&branches, &set(&["/gone-wt"])), vec!["Alpha", "alpha", "stale", "zeta"]);
    }

    #[test]
    fn parses_prunable_worktrees() {
        // `git worktree list --porcelain` as git prints it: the main worktree, a missing one
        // (prunable), a missing but locked one (not prunable), a detached one and a
        // prunable one without a reason.
        let porcelain = "worktree /work/repo\n\
                         HEAD 87cf3bd484ee9d674974be2630ce26ca55dbc8fe\n\
                         branch refs/heads/main\n\
                         \n\
                         worktree /old/repo-244\n\
                         HEAD a0ee202b0fc2af25d8ed9a5f19a95944fb7a930c\n\
                         branch refs/heads/feat/248-spartan\n\
                         prunable gitdir file points to non-existent location\n\
                         \n\
                         worktree /usb/repo-locked\n\
                         HEAD 03954424abcc6b3b504f708d844e07c09cab7ce1\n\
                         branch refs/heads/on-usb\n\
                         locked on a usb stick\n\
                         \n\
                         worktree /tmp/detached\n\
                         HEAD 03954424abcc6b3b504f708d844e07c09cab7ce1\n\
                         detached\n\
                         prunable\n\
                         \n\
                         worktree /old/with space\n\
                         HEAD 03954424abcc6b3b504f708d844e07c09cab7ce1\n\
                         branch refs/heads/x\n\
                         prunable gitdir file points to non-existent location\n\
                         \n";
        assert_eq!(parse_prunable_worktrees(porcelain), set(&["/old/repo-244", "/old/with space", "/tmp/detached"]));
        assert!(parse_prunable_worktrees("").is_empty());
        let crlf = "worktree /a\r\nHEAD 0\r\nbranch refs/heads/a\r\nprunable\r\n";
        assert_eq!(parse_prunable_worktrees(crlf), set(&["/a"]), "no trailing blank line, CRLF");
        assert!(parse_prunable_worktrees("prunable stray\n").is_empty(), "no worktree line");
        assert!(parse_prunable_worktrees("worktree /b\nbranch refs/heads/prunable\n").is_empty());
    }

    #[test]
    fn parses_ref_names() {
        let names = parse_ref_names("refs/heads/b\nrefs/heads/a/x\n\n").unwrap();
        assert_eq!(names.into_iter().collect::<Vec<_>>(), vec!["a/x", "b"]);
        assert!(parse_ref_names("").unwrap().is_empty());
        assert!(parse_ref_names("  a\n").is_err(), "not machine-readable output");
    }

    #[test]
    fn reads_the_patch_id_of_one_diff() {
        let id = "f2690d06053d166fc9f84eb6569b7070d6cbd3f3";
        assert_eq!(parse_patch_id(&format!("{id} 0000000000000000000000000000000000000000\n")), Some(id.into()));
        assert_eq!(parse_patch_id(&format!("\n{id}\n")), Some(id.into()));
        assert_eq!(parse_patch_id(""), None, "no diff, no id");
        assert_eq!(parse_patch_id("fatal: oops\n"), None, "not an id");
    }

    #[test]
    fn reads_the_deleted_tip() {
        let a = "a".repeat(40);
        let b = "b".repeat(64);
        assert_eq!(parse_deleted_tip(&format!("Deleted branch x (was {a}).\n")), Some(a.clone()));
        assert_eq!(parse_deleted_tip(&format!("Branch x entfernt (war {b}).\n")), Some(b));
        assert_eq!(parse_deleted_tip(&format!("Deleted branch {a} (was {}).\n", "c".repeat(40))), Some("c".repeat(40)));
        assert_eq!(parse_deleted_tip("Deleted branch alias (was refs/heads/main).\n"), None);
        assert_eq!(parse_deleted_tip(&format!("Deleted branch x (was {}).\n", &a[..12])), None, "abbreviated");
        assert_eq!(parse_deleted_tip(""), None);
    }

    #[test]
    fn reads_the_patch_ids_of_a_log() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let c = "c".repeat(40);
        let ids = parse_patch_ids(&format!("{a} {c}\n{b} {c}\r\n\n{a} {b}\n"));
        assert_eq!(ids.into_iter().collect::<Vec<_>>(), vec![a, b]);
        assert!(parse_patch_ids("").is_empty());
        assert!(parse_patch_ids("garbage line\n").is_empty());
    }

    #[test]
    fn makes_a_literal_pathspec() {
        assert_eq!(first_literal_pathspec("dir/*.md\0a.txt\0"), Some(":(literal)dir/*.md".into()));
        assert_eq!(first_literal_pathspec("with\nnewline\0"), Some(":(literal)with\nnewline".into()));
        let long = "d/".repeat(MAX_ARG_BYTES);
        assert_eq!(first_literal_pathspec(&format!("{long}\0b.txt\0")), Some(":(literal)b.txt".into()), "fits");
        assert_eq!(first_literal_pathspec(&long), None);
        assert_eq!(first_literal_pathspec(""), None);
    }

    #[test]
    fn reports_failures() {
        assert!(succeeded(&out(Some(0), "", "")));
        assert!(!succeeded(&out(Some(1), "", "")));
        assert!(!succeeded(&out(None, "", "")));
        assert_eq!(failure_message(&out(Some(1), "x", "  error: boom\n")), "error: boom");
        assert_eq!(failure_message(&out(Some(1), "fatal: out\n", " \n")), "fatal: out");
        assert_eq!(failure_message(&out(Some(128), "", "")), "git exited with status 128");
        assert_eq!(failure_message(&out(None, "", "")), "git was terminated by a signal");
    }

    #[test]
    fn validates_branch_names() {
        assert!(is_safe_branch_name("feature/x-1"));
        assert!(is_safe_branch_name("ünïcode"));
        assert!(!is_safe_branch_name(""));
        assert!(!is_safe_branch_name("-D"));
        assert!(!is_safe_branch_name("--upload-pack=evil"));
        assert!(!is_safe_branch_name("a b"));
        assert!(!is_safe_branch_name("a\nb"));
        assert!(!is_safe_branch_name("a\tb"));
        assert!(!is_safe_branch_name("a\u{7f}b"));
        // git allows non-ASCII whitespace and C1 controls in ref names.
        assert!(is_safe_branch_name("a\u{a0}b"));
        assert!(is_safe_branch_name("a\u{2003}b"));
        assert!(is_safe_branch_name("a\u{85}b"));
    }

    #[test]
    fn validates_object_ids() {
        assert!(is_object_id(&"a".repeat(40)));
        assert!(is_object_id(&"0123456789abcdef".repeat(4)));
        assert!(is_object_id(&"ABCDEF0123".repeat(4)));
        assert!(!is_object_id(&"a".repeat(39)));
        assert!(!is_object_id(&"g".repeat(40)));
        assert!(!is_object_id("HEAD"));
    }
}
