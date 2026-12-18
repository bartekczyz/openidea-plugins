#!/usr/bin/env bash
# Dependency-free tests for scripts/. Exits non-zero on the first failure.
set -euo pipefail

scripts=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck source=../lib/plugins.sh
. "$scripts/lib/plugins.sh"
# shellcheck source=../lib/commits.sh
. "$scripts/lib/commits.sh"
# shellcheck source=../lib/registry.sh
. "$scripts/lib/registry.sh"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
passed=0

fail() {
  printf 'FAIL: %s\n' "$1" >&2
  exit 1
}

# assert_eq <name> <expected> <actual>
assert_eq() {
  if [ "$2" != "$3" ]; then
    fail "$1"$'\n'"  expected: $(printf '%q' "$2")"$'\n'"  actual:   $(printf '%q' "$3")"
  fi
  passed=$((passed + 1))
}

# assert_status <name> <expected status> <command...>
assert_status() {
  local name=$1 expected=$2 status=0
  shift 2
  "$@" >/dev/null 2>&1 || status=$?
  assert_eq "$name (exit status)" "$expected" "$status"
}

# A fake checkout: two plugins, a folder that is not a plugin.
root="$tmp/repo"
mkdir -p "$root/plugins/git-branch-cleaner/src" "$root/plugins/other-plugin" "$root/plugins/not-a-plugin"
touch "$root/plugins/git-branch-cleaner/Cargo.toml" "$root/plugins/other-plugin/Cargo.toml"
export REPO_ROOT="$root"

map() { printf '%s\n' "$@" | paths_to_plugins; }

# --- paths_to_plugins ---
assert_eq "files of one plugin map to it once" "git-branch-cleaner" \
  "$(map plugins/git-branch-cleaner/src/git.rs plugins/git-branch-cleaner/plugin.toml)"
assert_eq "root files map to nothing" "" "$(map README.md lefthook.yml CONTRIBUTING.md)"
assert_eq "a script maps to every plugin" $'git-branch-cleaner\nother-plugin' "$(map scripts/lib/plugins.sh)"
assert_eq "ci.yml maps to every plugin" $'git-branch-cleaner\nother-plugin' "$(map .github/workflows/ci.yml)"
assert_eq "rustfmt.toml maps to every plugin" $'git-branch-cleaner\nother-plugin' "$(map rustfmt.toml)"
assert_eq "another workflow maps to nothing" "" "$(map .github/workflows/release.yml)"
assert_eq "a removed plugin maps to nothing" "" "$(map plugins/removed-plugin/x.rs)"
assert_eq "a folder without Cargo.toml maps to nothing" "" "$(map plugins/not-a-plugin/x.rs)"
assert_eq "a file directly in plugins/ maps to nothing" "" "$(map plugins/README.md)"
assert_eq "a deleted file of an existing plugin maps to it" "git-branch-cleaner" \
  "$(map plugins/git-branch-cleaner/src/deleted.rs)"
assert_eq "names are sorted and unique" $'git-branch-cleaner\nother-plugin' \
  "$(map plugins/other-plugin/a.rs plugins/git-branch-cleaner/a.rs plugins/other-plugin/b.rs)"
assert_eq "empty input maps to nothing" "" "$(printf '' | paths_to_plugins)"
assert_eq "all_plugins lists folders with a Cargo.toml" $'git-branch-cleaner\nother-plugin' "$(all_plugins)"

# --- is_conventional_subject ---
assert_status "scoped fix" 0 is_conventional_subject "fix(git-branch-cleaner): guard tip"
assert_status "breaking feat without scope" 0 is_conventional_subject "feat!: x"
assert_status "scoped breaking change" 0 is_conventional_subject "refactor(git-branch-cleaner)!: drop y"
assert_status "merge commit" 0 is_conventional_subject "Merge branch 'main'"
assert_status "revert commit" 0 is_conventional_subject 'Revert "fix: x"'
assert_status "no type" 1 is_conventional_subject "update stuff"
assert_status "empty description" 1 is_conventional_subject "fix: "
assert_status "unknown type" 1 is_conventional_subject "fixed: x"
assert_status "uppercase scope" 1 is_conventional_subject "fix(Git): x"

# --- registry_token_problem ---
assert_status "empty token is a problem" 1 registry_token_problem ""
assert_eq "empty token reason" "REGISTRY_TOKEN is not set" "$(registry_token_problem "" || true)"
assert_status "fine-grained token is a problem" 1 registry_token_problem "github_pat_abc"
case $(registry_token_problem "github_pat_abc" || true) in
  *"fine-grained"*"public_repo and workflow"*) passed=$((passed + 1)) ;;
  *) fail "fine-grained token reason names the fix" ;;
esac
assert_status "classic token is fine" 0 registry_token_problem "ghp_abc"
assert_eq "classic token prints nothing" "" "$(registry_token_problem "ghp_abc")"
assert_status "unknown prefix is not rejected" 0 registry_token_problem "something-else"

# --- registry_scopes_problem ---
assert_status "public_repo and workflow is fine" 0 registry_scopes_problem "public_repo, workflow"
assert_eq "enough scopes print nothing" "" "$(registry_scopes_problem "public_repo, workflow")"
assert_status "repo and workflow is fine" 0 registry_scopes_problem "repo, workflow"
assert_status "scope order does not matter" 0 registry_scopes_problem "workflow, public_repo"
assert_status "missing workflow is a problem" 1 registry_scopes_problem "public_repo"
case $(registry_scopes_problem "public_repo" || true) in
  *workflow*) passed=$((passed + 1)) ;;
  *) fail "missing workflow is named" ;;
esac
assert_status "missing public_repo is a problem" 1 registry_scopes_problem "workflow"
case $(registry_scopes_problem "workflow" || true) in
  *public_repo*) passed=$((passed + 1)) ;;
  *) fail "missing public_repo is named" ;;
esac
assert_status "no scopes is a problem" 1 registry_scopes_problem ""
assert_status "repo:status is not repo" 1 registry_scopes_problem "repo:status, workflow"
assert_status "admin:repo_hook is not repo" 1 registry_scopes_problem "admin:repo_hook, workflow"
assert_status "public_repo_x is not public_repo" 1 registry_scopes_problem "public_repo_x, workflow"

# --- registry_scopes_header ---
crlf_response=$'HTTP/2.0 200 OK\r\nContent-Type: application/json\r\nX-Oauth-Scopes: public_repo, workflow\r\nX-Ratelimit-Limit: 5000\r\n\r\n{"login":"x"}\n'
assert_eq "scopes header is read from CRLF output with any case" "public_repo, workflow" \
  "$(printf '%s' "$crlf_response" | registry_scopes_header)"
assert_eq "an empty scopes header is empty" "" \
  "$(printf 'HTTP/2.0 200 OK\r\nx-oauth-scopes: \r\n\r\n{}\n' | registry_scopes_header)"
assert_status "a missing scopes header is status 1" 1 \
  bash -c '. "$1"; printf "HTTP/2.0 200 OK\r\nContent-Type: x\r\n\r\n{}\n" | registry_scopes_header' _ "$scripts/lib/registry.sh"
assert_status "a header-like body line is ignored" 1 \
  bash -c '. "$1"; printf "HTTP/2.0 200 OK\r\n\r\nx-oauth-scopes: repo\n" | registry_scopes_header' _ "$scripts/lib/registry.sh"

# --- registry_compare_url ---
assert_eq "compare url" \
  "https://github.com/l0ng-ai/openidea-plugins/compare/main...bartekczyz:openidea-plugins-registry:bartek.tunnel-0.1.0?expand=1" \
  "$(registry_compare_url l0ng-ai/openidea-plugins bartekczyz/openidea-plugins-registry bartek.tunnel-0.1.0)"

# --- check-commit-msg.sh ---
printf 'fix(git-branch-cleaner): guard tip\n\nBody.\n' >"$tmp/good-msg"
printf '# comment\n\nchore: tidy\n' >"$tmp/commented-msg"
printf 'bad message\n' >"$tmp/bad-msg"
assert_status "check-commit-msg accepts a conventional message" 0 bash "$scripts/check-commit-msg.sh" "$tmp/good-msg"
assert_status "check-commit-msg skips comments and blank lines" 0 bash "$scripts/check-commit-msg.sh" "$tmp/commented-msg"
assert_status "check-commit-msg rejects a bad message" 1 bash "$scripts/check-commit-msg.sh" "$tmp/bad-msg"

# --- changed-plugins.sh and for-each-plugin.sh in a real git repository ---
# A git hook exports GIT_DIR and friends; they would point these tests at the real repository.
unset REPO_ROOT GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE
git_repo="$tmp/git"
mkdir -p "$git_repo/plugins/a-plugin/src" "$git_repo/plugins/b-plugin"
(
  cd "$git_repo"
  git init -q -b main
  git config user.email test@example.com
  git config user.name test
  touch plugins/a-plugin/Cargo.toml plugins/a-plugin/src/old.rs plugins/b-plugin/Cargo.toml README.md
  git add -A
  git commit -q -m "chore: init"
)
in_repo() { (cd "$git_repo" && "$@"); }

assert_eq "changed-plugins --all" $'a-plugin\nb-plugin' "$(in_repo bash "$scripts/changed-plugins.sh" --all)"
assert_eq "no change, no plugin" "" "$(in_repo bash "$scripts/changed-plugins.sh" HEAD)"
in_repo git rm -q plugins/a-plugin/src/old.rs
in_repo git commit -q -m "fix(a-plugin): drop old"
assert_eq "a committed deletion maps to its plugin" "a-plugin" "$(in_repo bash "$scripts/changed-plugins.sh" HEAD~1)"
echo x >"$git_repo/README.md"
assert_eq "an unstaged root change maps to nothing" "" "$(in_repo bash "$scripts/changed-plugins.sh" HEAD)"
echo x >"$git_repo/plugins/b-plugin/Cargo.toml"
assert_eq "an unstaged plugin change maps to it" "b-plugin" "$(in_repo bash "$scripts/changed-plugins.sh" HEAD)"
in_repo git add plugins/b-plugin/Cargo.toml
assert_eq "a staged plugin change maps to it" "b-plugin" "$(in_repo bash "$scripts/changed-plugins.sh" HEAD)"
assert_eq "an unknown base falls back to every plugin" $'a-plugin\nb-plugin' \
  "$(in_repo bash "$scripts/changed-plugins.sh" origin/main 2>/dev/null)"
assert_status "changed-plugins without arguments is a usage error" 2 in_repo bash "$scripts/changed-plugins.sh"

assert_eq "for-each-plugin runs in each plugin folder" $'== a-plugin\na-plugin\n== b-plugin\nb-plugin' \
  "$(in_repo bash "$scripts/for-each-plugin.sh" --all -- sh -c 'basename "$PWD"')"
assert_eq "for-each-plugin passes the base to the command" $'== b-plugin\nHEAD' \
  "$(in_repo bash "$scripts/for-each-plugin.sh" HEAD -- sh -c 'echo "$PLUGIN_BASE"')"
assert_eq "for-each-plugin runs every plugin when one fails" $'== a-plugin\n== b-plugin\nb-plugin' \
  "$(in_repo bash "$scripts/for-each-plugin.sh" --all -- sh -c '[ "$(basename "$PWD")" = b-plugin ] && echo b-plugin' 2>/dev/null || true)"
assert_status "for-each-plugin fails when one plugin fails" 1 \
  in_repo bash "$scripts/for-each-plugin.sh" --all -- sh -c '[ "$(basename "$PWD")" = b-plugin ]'
assert_status "for-each-plugin keeps a failure that is not 1 a failure" 1 \
  in_repo bash "$scripts/for-each-plugin.sh" --all -- sh -c 'exit 2'
assert_status "for-each-plugin without -- is a usage error" 2 in_repo bash "$scripts/for-each-plugin.sh" --all true

printf 'ok: %d assertions passed\n' "$passed"
