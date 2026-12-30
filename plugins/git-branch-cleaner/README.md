Git Branch Cleaner
==================

An [OpenIDEA](https://github.com/l0ng-ai/openidea) plugin that deletes local Git branches you no longer need: branches that have no upstream, or whose upstream branch is gone from the remote.

Usage
-----

1. Run **Delete Old Branches...** from the Git branches popup, the **Tools** menu, Find Action, or with **⌃⌘B** (Ctrl+Cmd+B; Ctrl+Win/Super+B on Windows/Linux — rebind in **Settings › Keymap**).
2. The **Branch Cleaner** tool window lists the local branches without a tracked branch: no upstream configured, or an upstream that no longer exists (`[gone]`). The current branch and branches checked out in other worktrees are never listed — unless that worktree's folder was deleted (`git worktree list` marks it `prunable`; a locked worktree never is). Branches already merged into HEAD are checked; the others are unchecked.
   - Squash merges count as merged: a branch whose changes reached HEAD as one squashed commit (as GitHub's "Squash and merge" does) is not an ancestor of HEAD, so the plugin compares patch ids instead — the branch's whole diff from its merge base with HEAD (`git diff` + `git patch-id --verbatim`, so whitespace, binary files (by their blob ids) and submodules count) against those of HEAD's commits since that base that touch the same files. A match, or a branch with no net change, is checked. If any of these read-only git commands fails (including a git whose `patch-id` lacks `--verbatim`), the branch is treated as not merged.
3. Adjust the checkboxes (**Select all** / **Select none** toggles every row), then press **Delete selected**.
   - If a selected branch was checked out in a deleted worktree folder, `git worktree prune` runs once first (git refuses to delete a branch of a worktree it still knows about). It forgets every worktree whose folder is gone.
   - Each branch is deleted with `git branch -d`. A squash-merged branch, which git refuses, is checked again against the repository as it is now and, if still merged, force-deleted without asking; otherwise it is handled like any other branch. If git refuses any other branch because it is not fully merged into HEAD, you are asked before it is force-deleted. A branch git considers in use (checked out, or being rebased or bisected, in any worktree) is never deleted.
   - A force delete removes a branch only while it still points at the commit that was checked (or that you confirmed): `git update-ref -d` with that commit as the expected value, right after `git branch -d` runs git's own checks again. A branch that moved in the meantime is kept and reported. Restore re-creates exactly the commits that were deleted.
   - Deletion runs as a cancellable background task; a notification lists what was deleted, kept or failed.
4. **Restore** in that notification re-creates the deleted branches at the commits they pointed to.

The list and your selection are kept in the plugin's storage, per project, so they are still there after the IDE unloads the idle plugin; a list is shown only in its own project, and only while its repository is still one of the project's. Press **Refresh** to re-read the repository.

Which repository: from the Git branches popup, the popup's repository; otherwise the only repository of the project, else the one containing the selected file or the active editor, else the one containing the project root (the same rules choose when the popup offers several).

Requirements: OpenIDEA 0.1.59 or newer (plugin API 1.22) and git 2.23 or newer.

Versions follow [Semantic Versioning](https://semver.org) since 1.0.0.

Permissions
-----------

| Capability | Why |
|---|---|
| `project.read` | Finds the project's root folder to pick the repository. |
| `vcs.read` | Lists the project's Git repositories and the repository chosen in the Git menu. |
| `process:git` (high risk) | Runs `git` to list branches and worktrees, check which are merged (or squash-merged) into HEAD, prune missing worktrees, delete the branches you select and restore them. |
| `storage` | Remembers the shown branch list and your selection while the plugin is idle. |

Development
-----------

The plugin lives in [`plugins/git-branch-cleaner`](https://github.com/bartekczyz/openidea-plugins/tree/main/plugins/git-branch-cleaner) of the [openidea-plugins](https://github.com/bartekczyz/openidea-plugins) monorepo; its root README covers setup and releases. Run these from `plugins/git-branch-cleaner`:

~~~sh
rustup target add wasm32-wasip2
cargo test                      # unit tests, MockHost flow tests, real-git contract test
cargo clippy --all-targets -- -D warnings
openidea-plugin build           # -> dist/plugin.wasm, validated like an install
openidea-plugin link            # load this folder: Settings › Plugins › Review Permissions… › Allow
~~~

Releases are built, signed and published by CI; see the monorepo README. Releases before the move: [bartekczyz/git-branch-cleaner](https://github.com/bartekczyz/git-branch-cleaner/releases).

Layout: `src/refs.rs`, `src/model.rs`, `src/report.rs` and `src/ui.rs` are pure logic (no IDE calls); `src/git.rs` and `src/lib.rs` talk to the IDE through the `openidea-plugin` SDK.

Credits
-------

Git Branch Cleaner ports the feature set of [gitcleaner](https://github.com/polivkadev/gitcleaner) by Pavel Polivka, an IntelliJ plugin licensed under the Apache License 2.0. This is an independent re-implementation written from a description of its behaviour; no code was copied. It is not affiliated with or endorsed by the original author.

License
-------

Apache License 2.0, see [LICENSE](LICENSE).
