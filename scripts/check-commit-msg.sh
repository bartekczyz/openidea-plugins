#!/usr/bin/env bash
# Usage: check-commit-msg.sh <commit message file>
# Fails unless the subject (the first line that is not blank or a # comment) is a Conventional Commit.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib/commits.sh
. "$here/lib/commits.sh"

subject=$(grep -v -e '^#' -e '^[[:space:]]*$' "$1" | head -n 1 || true)
if is_conventional_subject "$subject"; then
  exit 0
fi
cat >&2 <<MSG
Commit subject does not follow Conventional Commits: "$subject"
Expected: <type>(<scope>)!: <description>, for example
  fix(git-branch-cleaner): keep branches checked out in a worktree
Types: feat fix perf refactor docs test build ci chore style revert. Scope: a plugin folder, or none.
MSG
exit 1
