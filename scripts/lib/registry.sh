# Registry release helpers. Sourced; no side effects.

# registry_token_problem <token>: status 0 and no output when the token looks usable;
# otherwise one line saying why not and status 1. Only the prefix is inspected.
registry_token_problem() {
  case $1 in
    "")
      echo "REGISTRY_TOKEN is not set"
      return 1
      ;;
    github_pat_*)
      echo "REGISTRY_TOKEN is a fine-grained token; GitHub does not let those open pull requests in public repositories you are not a member of. Use a classic token with the public_repo and workflow scopes (see README \"Release secrets\")."
      return 1
      ;;
  esac
}

# registry_scopes_problem <scopes>: <scopes> is the value of GitHub's X-OAuth-Scopes header
# (comma separated, may be empty). Status 0 and no output when it has repo or public_repo, and
# workflow; otherwise one line naming what is missing and status 1. Whole scope names only.
# workflow is needed because the PR branch is cut from upstream main, whose workflow files change.
registry_scopes_problem() {
  local has_repo=0 has_workflow=0 scope missing=
  while IFS= read -r scope; do
    case $scope in
      repo | public_repo) has_repo=1 ;;
      workflow) has_workflow=1 ;;
    esac
  done < <(printf '%s\n' "$1" | tr ',' '\n' | tr -d ' \r')
  [ "$has_repo" = 1 ] || missing="public_repo"
  [ "$has_workflow" = 1 ] || missing="${missing:+$missing and }workflow"
  [ -z "$missing" ] && return 0
  echo "REGISTRY_TOKEN lacks the $missing scope (it has: ${1:-none}). Use a classic token with the public_repo and workflow scopes (see README \"Release secrets\")."
  return 1
}

# registry_scopes_header: reads \`gh api -i\` output on stdin and prints the X-OAuth-Scopes value
# (header name in any case, CRLF line endings). Status 1 when the header is absent, as it is for
# tokens that are not classic.
registry_scopes_header() {
  local line
  line=$(tr -d '\r' | sed '/^$/q' | grep -i -m1 '^x-oauth-scopes:') || return 1
  printf '%s\n' "${line#*:}" | sed 's/^ *//; s/ *$//'
}

# registry_compare_url <registry owner/repo> <fork owner/repo> <branch>: the page that opens
# a pull request from the fork branch into the registry's main by hand.
registry_compare_url() {
  local fork=$2
  printf 'https://github.com/%s/compare/main...%s:%s:%s?expand=1\n' "$1" "${fork%%/*}" "${fork#*/}" "$3"
}
